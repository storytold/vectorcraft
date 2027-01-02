//! The tiles of an overprinting pattern fill, written or expanded as art of their own.
//!
//! A pattern fill overprints as one: its finished tiles print over what is below the fill, while the
//! objects of a tile keep covering one another. Art has one overprint setting for each paint, so a
//! paint is marked to overprint only where that leaves the tile's own colors as they are.

use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_color::{BlendMode, Color, Paint};

use crate::node::clipping_path_in;
use crate::pattern::MAX_COMPARED_TILE_OBJECTS;
use crate::{AppearanceItem, FillLayer, Node, NodeKind, PatternDef};

/// Whether tiles `tile`, the art of one tile of pattern fill `f`, can overprint as the fill does: the
/// fill overprints in Normal mode, and no art in the tile could blend with what is under the object.
pub fn can_overprint(f: &FillLayer, tile: &[Node]) -> bool {
    overprints(f) && !tile.iter().any(may_blend_through)
}

/// `tile`, one tile of the art of pattern `def`, as fill `f` of that pattern prints it: with the
/// overprints of [`overprint_tiles`] where the fill overprints. The count includes stored fills, strokes,
/// and runs of type, with at least one count per object. Past [`MAX_COMPARED_TILE_OBJECTS`], the art keeps
/// its own overprint settings. The flag is true if any tile art still knocks out what is below the fill.
pub fn printed_tile(f: &FillLayer, def: &PatternDef, mut tile: Vec<Node>) -> (Vec<Node>, bool) {
    if !overprints(f) {
        return (tile, false);
    }
    if tile.iter().map(compared_paints).sum::<usize>() <= MAX_COMPARED_TILE_OBJECTS && can_overprint(f, &tile) {
        overprint_tiles(&mut tile, def);
    }
    let knocks_out = tile.iter().any(knocks_out);
    (tile, knocks_out)
}

/// How many paints [`overprint_art`] compares at most for `n`: an object counts for each of its fills and
/// strokes and for each run of its type, and at least once.
fn compared_paints(n: &Node) -> usize {
    let mut count = 0;
    n.walk(&mut |c| {
        let own = match &c.kind {
            NodeKind::Text(t) => t.runs.len() + t.type_path_paint.as_deref().map_or(0, |frame| frame.items.len()),
            _ => 0,
        };
        count += (c.appearance.items.len() + own).max(1);
    });
    count
}

/// Whether fill `f` prints over what is below it.
fn overprints(f: &FillLayer) -> bool {
    f.overprint && f.blend == BlendMode::Normal
}

/// Whether `i` paints anything.
fn paints(i: &AppearanceItem) -> bool {
    i.visible() && i.opacity() > 0.0 && !i.paint().is_none() && !matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0)
}

/// Whether `n` knocks out. Isolated art overprints only inside its own object or group.
fn knocks_out(n: &Node) -> bool {
    if !n.visible || n.opacity <= 0.0 {
        return false;
    }
    let any = |items: &[AppearanceItem]| items.iter().any(|i| paints(i) && (i.blend() != BlendMode::Normal || !i.overprint()));
    n.isolate
        || n.blend != BlendMode::Normal
        || any(&n.appearance.items)
        || match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => false,
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| knocks_out(c)),
            NodeKind::Text(t) => {
                t.type_path_paint.as_deref().is_some_and(|frame| any(&frame.items))
                    || t.runs.iter().map(|r| &r.style).any(|s| {
                        let (fills, strokes) = run_paints(s);
                        (fills && !s.overprint_fill) || (strokes && !s.overprint_stroke)
                    })
            }
            NodeKind::Image(_) => !n.colorize_overprints(),
            _ => true,
        }
}

/// Whether the fill and the stroke of characters in `style` paint: neither does at 0% opacity.
fn run_paints(style: &crate::CharStyle) -> (bool, bool) {
    (!style.fill.is_none() && style.fill_opacity > 0.0, style.has_stroke() && style.stroke_opacity > 0.0)
}

/// Can tile art `n` blend with the art under the object: with a blend mode of its own, or one that
/// a symbol, a placed document, a brush or a visible effect in it can have?
fn may_blend_through(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    let mut may = false;
    n.walk(&mut |c| {
        let shown = |e: &[crate::Effect]| e.iter().any(|e| e.visible);
        let frame = match &c.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref(),
            _ => None,
        };
        let mut items = c.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items)).filter(|i| i.visible());
        may = may
            || matches!(c.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
            || shown(&c.appearance.effects)
            || frame.is_some_and(|a| shown(&a.effects))
            || items.any(|i| {
                let brushed = matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
                shown(i.effects()) || (!i.paint().is_none() && (brushed || i.blend() != BlendMode::Normal))
            });
    });
    may || n.blend != BlendMode::Normal || (!n.isolate && n.blends_through())
}

/// Make `tiles`, the placed art of pattern `def`, overprint what is under them as the pattern fill
/// does. A fill overprints as one, so the colors of the tiles don't mix with each other: a paint
/// over a different paint of its tile keeps knocking out, unless it would look the same ([`hides`]).
/// Where the art of a tile can reach the next tile, so does each paint that differs from another one
/// of the tile. Every tile gets the same overprints.
pub fn overprint_tiles(tiles: &mut [Node], def: &PatternDef) {
    let (first, others) = tiles.split_at_mut(def.art.len().min(tiles.len()));
    if first.is_empty() {
        return;
    }
    let mut under = vec![];
    // The instance at no offset draws the art moved by the tile's origin. Brushes and effects, which
    // can be plain art in `tiles` already, reach past the box of what they are on.
    let art = def.art.iter().filter_map(|a| a.visual_bounds()).reduce(|a, b| a.union(b)).map(|b| b - def.tile.origin().to_vec2());
    if def.art.iter().any(|a| may_blend_through(a)) || art.is_none_or(|art| def.offsets_covering(art).len() != 1) {
        for n in first.iter() {
            overprint_art(&mut n.clone(), &mut under);
        }
        let anywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
        under.iter_mut().for_each(|entry| entry.bounds = anywhere);
    }
    for n in first.iter_mut() {
        overprint_art(n, &mut under);
    }
    for tile in others.chunks_mut(first.len()) {
        tile.iter_mut().zip(first.iter()).for_each(|(n, marked)| copy_overprints(marked, n));
    }
}

/// A paint's bounds and its color when flat and opaque.
struct ComparedPaint {
    bounds: Rect,
    color: Option<Paint>,
    stroke: bool,
}

/// Compares `n` with the paints below it and adds its own paints in drawing order.
fn overprint_art(n: &mut Node, under: &mut Vec<ComparedPaint>) {
    if !n.visible {
        return;
    }
    let Some(b) = n.visual_bounds() else { return };
    if !n.has_default_transparency() {
        under.push(ComparedPaint { bounds: b, color: None, stroke: false });
        return;
    }
    let below = n.appearance.contents_at();
    overprint_items(&mut n.appearance.items[..below], b, under, true);
    match &mut n.kind {
        // A compound path paints its outline with its own fills and strokes alone.
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
            let clipping = if *clip { clipping_path_in(children) } else { None };
            let before = clipping.map(|i| {
                let before = children[i].clone();
                let start = under.len();
                overprint_art(Arc::make_mut(&mut children[i]), under);
                // Fills and text frame paint are below the clipped art.
                let mut strokes = vec![];
                for entry in under.split_off(start) {
                    if entry.stroke {
                        strokes.push(entry);
                    } else {
                        under.push(entry);
                    }
                }
                (i, before, strokes)
            });
            for (i, c) in children.iter_mut().enumerate() {
                if Some(i) != clipping {
                    overprint_art(Arc::make_mut(c), under);
                }
            }
            // The strokes of the clipping object are drawn over the art it clips.
            if let Some((i, before, strokes)) = before {
                knock_out_strokes(&before, Arc::make_mut(&mut children[i]), under);
                under.extend(strokes);
            }
        }
        NodeKind::Text(t) => {
            if let Some(frame) = t.type_path_paint.as_deref_mut() {
                overprint_items(&mut frame.items, b, under, false);
            }
            // The different paints of the runs, and whether each is opaque and a stroke's. The run before
            // often has the same.
            let mut own: Vec<(Paint, bool, bool)> = vec![];
            let mut seen = HashSet::new();
            let (mut last_fill, mut last_stroke) = (None, None);
            for style in t.runs.iter_mut().map(|r| &mut r.style) {
                let (fills, strokes) = run_paints(style);
                // Letters can reach over those of an earlier run, and the runs have one box together.
                let overprints =
                    |paint: &Paint| overprints_over(paint, b, under) && own.iter().all(|(earlier, opaque, _)| *opaque && hides(paint, earlier));
                let (opaque_fill, opaque_stroke) = (style.fill_opacity >= 1.0, style.stroke_opacity >= 1.0);
                style.overprint_fill |= fills && overprints(&style.fill);
                style.overprint_stroke |= strokes && overprints(&style.stroke) && (!fills || (opaque_fill && hides(&style.stroke, &style.fill)));
                for (drawn, paint, opaque, stroke, last) in
                    [(fills, &style.fill, opaque_fill, false, &mut last_fill), (strokes, &style.stroke, opaque_stroke, true, &mut last_stroke)]
                {
                    if drawn && !last.as_ref().is_some_and(|(p, o)| p == paint && *o == opaque) {
                        if seen.insert((stroke, opaque, format!("{paint:?}"))) {
                            own.push((paint.clone(), opaque, stroke));
                        }
                        *last = Some((paint.clone(), opaque));
                    }
                }
            }
            let compared =
                |(paint, opaque, stroke): (Paint, bool, bool)| ComparedPaint { bounds: b, color: flat_color(&paint).filter(|_| opaque), stroke };
            under.extend(own.into_iter().map(compared));
        }
        NodeKind::Image(_) => {
            // The color fades with the pixels: it hides nothing, and no color over it is known to hide it.
            if n.extras().colorize.as_deref().is_some_and(|p| !p.is_none()) && !under.iter().any(|entry| overlap(entry.bounds, b)) {
                n.extras_mut().colorize_overprint = true;
            }
            under.push(ComparedPaint { bounds: b, color: None, stroke: false });
        }
        _ => under.push(ComparedPaint { bounds: b, color: None, stroke: false }),
    }
    overprint_items(&mut n.appearance.items[below..], b, under, true);
}

/// Take back the overprints given to the strokes of clipping object `n`, `before` without them, that
/// would mix with one of the paints `under`, those of the art it clips included.
fn knock_out_strokes(before: &Node, n: &mut Node, under: &[ComparedPaint]) {
    let Some(b) = n.visual_bounds() else { return };
    for (i, was) in n.appearance.items.iter_mut().zip(&before.appearance.items) {
        if matches!(i, AppearanceItem::Stroke(_)) && i.overprint() && !was.overprint() && !overprints_over(i.paint(), b, under) {
            *i.overprint_mut() = false;
        }
    }
    if let (NodeKind::Text(was), NodeKind::Text(t)) = (&before.kind, &mut n.kind) {
        for (r, was) in t.runs.iter_mut().zip(&was.runs) {
            r.style.overprint_stroke &= was.style.overprint_stroke || overprints_over(&r.style.stroke, b, under);
        }
    }
    for (c, was) in n.children_mut().into_iter().flatten().zip(before.children().into_iter().flatten()) {
        knock_out_strokes(was, Arc::make_mut(c), under);
    }
}

/// `paint` when it is one color everywhere.
fn flat_color(paint: &Paint) -> Option<Paint> {
    matches!(paint, Paint::Solid { .. }).then(|| paint.clone())
}

/// Compares paints inside `b` and flags strokes that a clipping group draws above its art.
fn overprint_items(items: &mut [AppearanceItem], b: Rect, under: &mut Vec<ComparedPaint>, defer_strokes: bool) {
    for i in items {
        if !paints(i) {
            continue;
        }
        if overprints_over(i.paint(), b, under) {
            *i.overprint_mut() = true;
        }
        under.push(ComparedPaint {
            bounds: b,
            color: flat_color(i.paint()).filter(|_| i.opacity() >= 1.0),
            stroke: defer_strokes && matches!(i, AppearanceItem::Stroke(_)),
        });
    }
}

/// Does `paint`, drawn inside `b`, look the same over the paints `under` when it overprints them?
fn overprints_over(paint: &Paint, b: Rect, under: &[ComparedPaint]) -> bool {
    under.iter().all(|entry| !overlap(entry.bounds, b) || entry.color.as_ref().is_some_and(|p| hides(paint, p)))
}

/// Do `a` and `b` share an area?
fn overlap(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Does flat color `top` cover all of flat color `under` when it overprints it: the same paint, or
/// colors without a swatch of which `top` has at least as much of every ink? The inks of different
/// RGB colors depend on the color settings.
fn hides(top: &Paint, under: &Paint) -> bool {
    if top == under {
        return true;
    }
    let (Paint::Solid { color: top, swatch: None, .. }, Paint::Solid { color: under, swatch: None, .. }) = (top, under) else { return false };
    match (*top, *under) {
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => c >= c2 && m >= m2 && y >= y2 && k >= k2,
        (Color::Gray { k }, Color::Gray { k: k2 }) => k >= k2,
        _ => false,
    }
}

/// Give the paints of `to` and of the art in it the overprint of those of `from`, another copy of
/// the same art.
fn copy_overprints(from: &Node, to: &mut Node) {
    for (i, marked) in to.appearance.items.iter_mut().zip(&from.appearance.items) {
        *i.overprint_mut() = marked.overprint();
    }
    if from.extras().colorize_overprint && !to.extras().colorize_overprint {
        to.extras_mut().colorize_overprint = true;
    }
    if let (NodeKind::Text(marked), NodeKind::Text(t)) = (&from.kind, &mut to.kind) {
        if let (Some(marked), Some(frame)) = (&marked.type_path_paint, t.type_path_paint.as_deref_mut()) {
            for (i, marked) in frame.items.iter_mut().zip(&marked.items) {
                *i.overprint_mut() = marked.overprint();
            }
        }
        for (r, marked) in t.runs.iter_mut().zip(&marked.runs) {
            (r.style.overprint_fill, r.style.overprint_stroke) = (marked.style.overprint_fill, marked.style.overprint_stroke);
        }
    }
    for (c, marked) in to.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
        copy_overprints(marked, Arc::make_mut(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, CharStyle, NodeId, TextKind, TextObject};

    /// A square from (`x`, `x`) to 10 past it, filled with `color`.
    fn square(x: f64, color: Color) -> Node {
        let rect = Rect::new(x, x, x + 10.0, x + 10.0);
        Node::path(NodeId(0), craft_geom::shapes::rectangle(rect), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
    }

    /// Whether each object of a 40 pt tile of `art` overprints under a fill with overprint `overprint`
    /// in `blend`, and whether the tile knocks out.
    fn printed(art: Vec<Node>, overprint: bool, blend: BlendMode) -> (Vec<bool>, bool) {
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..PatternDef::new("Tile", art.into_iter().map(Arc::new).collect()) };
        let f = FillLayer { overprint, blend, ..FillLayer::new(crate::pattern::pattern_paint("Tile")) };
        let (tile, knocks_out) = printed_tile(&f, &def, def.tile_art());
        (tile.iter().map(|n| n.appearance.items.iter().any(AppearanceItem::overprint)).collect(), knocks_out)
    }

    /// Objects apart from each other overprint with their fill. One over another color knocks out, as do
    /// all of a tile that could blend with what is below. A fill that doesn't overprint in Normal mode
    /// leaves its tiles as they are.
    #[test]
    fn a_tile_overprints_with_its_fill_where_its_colors_stay_apart() {
        let (cyan, yellow) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let normal = BlendMode::Normal;
        let apart = || vec![square(5.0, cyan), square(20.0, yellow)];
        assert_eq!(printed(apart(), true, normal), (vec![true, true], false));
        assert_eq!(printed(vec![square(5.0, cyan), square(8.0, yellow)], true, normal), (vec![true, false], true));
        let mut transparent = square(5.0, cyan);
        transparent.appearance.fill_mut().unwrap().opacity = 0.0;
        assert_eq!(printed(vec![transparent, square(8.0, yellow)], true, normal), (vec![false, true], false));
        let mut blended = square(20.0, yellow);
        blended.blend = BlendMode::Multiply;
        assert_eq!(printed(vec![square(5.0, cyan), blended], true, normal), (vec![false, false], true));
        let mut overprinting = square(20.0, yellow);
        overprinting.appearance.fill_mut().unwrap().overprint = true;
        assert_eq!(printed(vec![overprinting.clone()], true, normal), (vec![true], false));
        let mut blended_fill = overprinting.clone();
        blended_fill.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        assert_eq!(printed(vec![blended_fill], true, normal), (vec![true], true));
        let mut blended_object = overprinting.clone();
        blended_object.blend = BlendMode::Multiply;
        assert_eq!(printed(vec![blended_object], true, normal), (vec![true], true));
        let mut isolated_object = overprinting.clone();
        isolated_object.isolate = true;
        assert_eq!(printed(vec![isolated_object], true, normal), (vec![true], true));
        let mut blended_group = Node::group(NodeId(0), vec![Arc::new(overprinting.clone())]);
        blended_group.blend = BlendMode::Multiply;
        assert_eq!(printed(vec![blended_group], true, normal), (vec![false], true));
        let mut isolated_group = Node::group(NodeId(0), vec![Arc::new(overprinting)]);
        isolated_group.isolate = true;
        assert_eq!(printed(vec![isolated_group], true, normal), (vec![false], true));
        assert_eq!(printed(apart(), false, normal), (vec![false, false], false));
        assert_eq!(printed(apart(), true, BlendMode::Multiply), (vec![false, false], false));
    }

    /// A character stroke overprints over an opaque fill it hides, but not over a see-through one, and
    /// characters at 0% opacity don't make the tile knock out.
    #[test]
    fn character_opacity_counts_in_the_overprints_of_a_tile() {
        let print = |fill_opacity, stroke_opacity| {
            let ink = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
            let style = CharStyle { fill: ink.clone(), stroke: ink, stroke_width: 1.0, fill_opacity, stroke_opacity, ..CharStyle::default() };
            let text = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(5.0, 20.0), "A", style))));
            let def = PatternDef { tile: Rect::new(0.0, 0.0, 400.0, 400.0), ..PatternDef::new("Tile", vec![Arc::new(text)]) };
            let f = FillLayer { overprint: true, ..FillLayer::new(crate::pattern::pattern_paint("Tile")) };
            let (tile, knocks_out) = printed_tile(&f, &def, def.tile_art());
            let NodeKind::Text(t) = &tile[0].kind else { panic!("not type") };
            (t.runs[0].style.overprint_fill, t.runs[0].style.overprint_stroke, knocks_out)
        };
        assert_eq!(print(1.0, 1.0), (true, true, false));
        assert_eq!(print(0.5, 1.0), (true, false, true));
        assert_eq!(print(0.0, 0.0), (false, false, false));
    }

    /// The stroke of a clipping path, drawn over the art it clips, knocks out over another color there, and
    /// overprints over its own color.
    #[test]
    fn a_clipping_paths_stroke_knocks_out_over_the_art_it_clips() {
        let (cyan, yellow) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        for (clipped, overprints) in [(yellow, false), (cyan, true)] {
            let mut clip = square(5.0, cyan);
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(cyan), 1.0).into();
            if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                *clipping = true;
            }
            let children = vec![Arc::new(clip), Arc::new(square(8.0, clipped))];
            let mut art = [Node::new(NodeId(0), NodeKind::Group { children, clip: true })];
            let def = PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..PatternDef::new("Tile", vec![Arc::new(art[0].clone())]) };
            overprint_tiles(&mut art, &def);
            let children = art[0].children().unwrap();
            assert_eq!(children[0].appearance.stroke().unwrap().overprint, overprints);
            assert!(children[1].appearance.fill().unwrap().overprint);
        }
    }

    /// A clipping path's fill is below the art it clips, even when stored last.
    #[test]
    fn a_clipping_paths_fill_makes_the_art_it_clips_knock_out() {
        let (cyan, yellow) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let mut clip = square(5.0, cyan);
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let children = vec![Arc::new(square(8.0, yellow)), Arc::new(clip)];
        let mut art = [Node::new(NodeId(0), NodeKind::Group { children, clip: true })];
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..PatternDef::new("Tile", vec![Arc::new(art[0].clone())]) };
        overprint_tiles(&mut art, &def);
        let children = art[0].children().unwrap();
        assert!(children[1].appearance.fill().unwrap().overprint);
        assert!(!children[0].appearance.fill().unwrap().overprint);
    }

    /// A clipping text frame's stroke is below the art it clips.
    #[test]
    fn a_clipping_text_frame_stroke_makes_the_art_it_clips_knock_out() {
        let (cyan, yellow) = (Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 1.0, 0.0));
        let style = CharStyle { fill: Paint::None, ..CharStyle::default() };
        let mut text = TextObject::point(craft_geom::Point::ZERO, "A", style);
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(5.0, 5.0, 25.0, 25.0)) };
        text.type_path_paint = Some(Box::new(Appearance::basic(Paint::None, Paint::solid(cyan), 4.0)));
        let mut clip = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
        clip.set_clipping_path(true);
        let children = vec![Arc::new(clip), Arc::new(square(6.0, yellow))];
        let mut art = [Node::new(NodeId(0), NodeKind::Group { children, clip: true })];
        // The box of the type counts the longest miter that the stroke can have, and must stay in its tile.
        let def = PatternDef { tile: Rect::new(-20.0, -20.0, 80.0, 80.0), ..PatternDef::new("Tile", vec![Arc::new(art[0].clone())]) };
        overprint_tiles(&mut art, &def);
        let children = art[0].children().unwrap();
        let NodeKind::Text(text) = &children[0].kind else { panic!("expected clipping text") };
        assert!(text.type_path_paint.as_ref().unwrap().stroke().unwrap().overprint);
        assert!(!children[1].appearance.fill().unwrap().overprint);
    }

    /// Letters in another color than those of an earlier run of one type object knock out, since they can overlap. Letters
    /// that look the same over them overprint.
    #[test]
    fn letters_over_another_color_of_their_type_object_knock_out() {
        let [cyan, magenta, blue] = [[1.0, 0.0], [0.0, 1.0], [1.0, 1.0]].map(|[c, m]| Paint::solid(Color::cmyk(c, m, 0.0, 0.0)));
        let filled = |paint: &Paint| CharStyle { size: 5.0, fill: paint.clone(), ..CharStyle::default() };
        let stroked = |paint: &Paint| CharStyle { stroke: paint.clone(), stroke_width: 0.5, ..filled(&Paint::None) };
        for (second, overprints) in [
            (filled(&magenta), [false, false]),
            (filled(&cyan), [true, false]),
            (filled(&blue), [true, false]),
            (stroked(&magenta), [false, false]),
            (stroked(&blue), [false, true]),
        ] {
            let what = format!("{:?} and {:?}", second.fill, second.stroke);
            let mut text = TextObject::point(craft_geom::Point::new(10.0, 20.0), "A", filled(&cyan));
            text.runs.push(crate::TextRun::new("B", CharStyle { tracking: -900.0, ..second }));
            let art = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
            let def = PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..PatternDef::new("Tile", vec![Arc::new(art.clone())]) };
            let f = FillLayer { overprint: true, ..FillLayer::new(crate::pattern::pattern_paint("Tile")) };
            let (tile, knocks_out) = printed_tile(&f, &def, vec![art]);
            let NodeKind::Text(text) = &tile[0].kind else { panic!("expected type") };
            let marked: Vec<[bool; 2]> = text.runs.iter().map(|r| [r.style.overprint_fill, r.style.overprint_stroke]).collect();
            assert_eq!(marked, [[true, false], overprints], "{what}");
            assert_eq!(knocks_out, overprints == [false, false], "{what}");
        }
    }

    /// Tile art keeps its own overprint settings past the paint limit.
    #[test]
    fn a_tile_of_too_many_paints_knocks_out() {
        let squares = |count: usize| (0..count).map(|_| square(5.0, Color::BLACK)).collect::<Vec<_>>();
        let paints = compared_paints(&square(5.0, Color::BLACK));
        let most = MAX_COMPARED_TILE_OBJECTS / paints;
        assert_eq!(printed(squares(most), true, BlendMode::Normal), (vec![true; most], false));
        let mut over_limit = squares(most + 1);
        over_limit[0].appearance.fill_mut().unwrap().overprint = true;
        let mut expected = vec![false; most + 1];
        expected[0] = true;
        assert_eq!(printed(over_limit, true, BlendMode::Normal), (expected, true));
    }
}
