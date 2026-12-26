use super::{Affine, AppearanceItem, Arc, Document, Node, NodeKind, Rect, StrokeLayer, brush_fx, effects};

/// Most pixels from the origin that a shape handed to the rasterizer may reach, or a stroke be
/// wide. A document's art stays within 4 million points, 2.6 billion pixels at the closest zoom.
/// Geometry far beyond that (from a malformed file) makes vello_cpu panic on a worker thread or ask
/// for more memory than there is, either of which ends the app: it is left undrawn.
const MAX_DEVICE: f64 = 1e10;

/// Can a shape of `n` whose control points have the box `control` (`BezPath::control_box`) be
/// drawn through `view`: its control points (finite) within [`MAX_DEVICE`] pixels, and its visible
/// strokes no wider?
pub(crate) fn drawable(control: Rect, view: Affine, n: &Node) -> bool {
    let b = view.transform_rect_bbox(control);
    let scale = view.determinant().abs().sqrt();
    let widest = n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(st) = i { Some(st.width) } else { None }).fold(0.0, f64::max);
    device_bounds(b) && (widest * scale).is_finite() && widest * scale <= MAX_DEVICE
}

/// Whether a box can be handed to the rasterizer in device coordinates.
pub(crate) fn device_bounds(b: Rect) -> bool {
    [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= MAX_DEVICE)
}

/// Exactly one visible painted item, a fill with its own Normal blend and full opacity (one
/// paint operation, so an object blend mode can be applied per draw).
pub(crate) fn single_plain_fill(n: &Node) -> bool {
    let mut painted = n.appearance.items.iter().filter(|i| match i {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0,
    });
    matches!((painted.next(), painted.next()), (Some(AppearanceItem::Fill(f)), None) if f.blend == vectorcraft_color::BlendMode::Normal && f.opacity >= 1.0 && !matches!(f.paint, vectorcraft_color::Paint::Pattern { .. }))
}

/// A knockout element whose opaque paint covers exactly its knockout shape. The caller limits
/// source-over substitution to binary coverage, retaining analytical AA's intermediate rounding.
pub(crate) fn opaque_knockout_fill(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
        && n.opacity >= 1.0
        && n.blend == vectorcraft_color::BlendMode::Normal
        && !n.isolate
        && n.extras().mask.is_none()
        && !crate::fx::has_fx(n)
        && !crate::fx::has_object_fx(n)
        && single_plain_fill(n)
        && n.appearance
            .items
            .iter()
            .any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && matches!(f.paint, vectorcraft_color::Paint::Solid { .. })))
}

/// Whether `n` draws no art of the document besides its own and that of its children: it has no
/// opacity mask, pattern or brush, no 3D effect with a symbol on its surfaces, and no plug-in
/// effect that paints its pieces (they can name patterns).
fn draws_own_art(n: &Node) -> bool {
    n.extras().mask.is_none()
        && n.appearance
            .items
            .iter()
            .all(|i| !matches!(i.paint(), vectorcraft_color::Paint::Pattern { .. }) && !matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
        && effects::graphic_symbols(n).is_empty()
        && !effects::has_painted_plugin_effect(n)
}

/// A path, compound path, image, mesh or type that draws no other art of the document
/// ([`draws_own_art`], for type also of its characters and its type path, without inline graphics),
/// so no knockout group is drawn in it.
pub(crate) fn plain_leaf(n: &Node) -> bool {
    let pattern = |p: &vectorcraft_color::Paint| matches!(p, vectorcraft_color::Paint::Pattern { .. });
    let leaf = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) => true,
        NodeKind::Text(t) => {
            t.runs.iter().all(|r| r.inline.is_none() && !pattern(&r.style.fill) && !pattern(&r.style.stroke))
                && n.type_path_shape().is_none_or(|p| draws_own_art(&p))
        }
        _ => false,
    };
    leaf && draws_own_art(n)
}

/// A plain leaf or a group that draws only plain leaves, checking just its immediate children.
pub(crate) fn draws_only_leaves(n: &Node) -> bool {
    plain_leaf(n) || matches!(&n.kind, NodeKind::Group { children, .. } if draws_own_art(n) && children.iter().all(|c| plain_leaf(c)))
}

/// Number of visible painted fill/stroke items (opacity folding is exact only for one). A dashed
/// stroke is one paint: its dashes are outlined into one path and filled once, so overlapping
/// dashes don't darken where they overlap. A dashed brush stroke draws its pieces one by one, so
/// it takes the layered path, with or without other paints.
pub(crate) fn painted_items(n: &Node) -> usize {
    n.appearance
        .items
        .iter()
        .filter(|i| match i {
            AppearanceItem::Fill(f) => f.visible && !f.paint.is_none() && matches!(f.paint, vectorcraft_color::Paint::Solid { .. }),
            AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0 && matches!(s.paint, vectorcraft_color::Paint::Solid { .. }),
        })
        .count()
        .max(if n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(f) if f.visible && !matches!(f.paint, vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::None)) || matches!(i, AppearanceItem::Stroke(s) if s.visible && (!matches!(s.paint, vectorcraft_color::Paint::Solid { .. } | vectorcraft_color::Paint::None) || (s.dash.is_some() && s.brush.is_some() && !s.paint.is_none())))) { 2 } else { 0 })
}

/// Whether `st` is one of `n`'s own strokes (the strokes of the brush art drawn for `n` are not).
pub(crate) fn owns_stroke(n: &Node, st: &StrokeLayer) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if std::ptr::eq(s, st)))
}

/// Symbol art `art` stained by instance `inst` ([`instance_art`]) and placed by `xf`, with
/// its strokes scaled by `stroke_scale`; `None` keeps their weights.
pub(crate) fn place(art: &Node, xf: Affine, stroke_scale: Option<f64>, inst: Option<&Node>) -> Arc<Node> {
    let mut placed = match inst {
        Some(i) => brush_fx::instance_art(art, i),
        None => art.clone(),
    };
    placed.transform(xf, vectorcraft_doc::Scaling { strokes: stroke_scale.is_some(), stroke_scale, ..Default::default() });
    Arc::new(placed)
}

/// Does `n` hold, in it or in the opacity masks of the objects in it, a symbol instance, type
/// with an inline graphic, an image, a placed document, or an object or a fill or stroke with a
/// visible raster effect?
pub(crate) fn depends_on_document(n: &Node) -> bool {
    let raster = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible && effects::is_raster(&e.id));
    let mut depends = false;
    n.walk(&mut |c| {
        depends |= match &c.kind {
            NodeKind::SymbolInstance { .. } | NodeKind::Image(_) | NodeKind::PlacedDocument(_) => true,
            NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
            _ => false,
        } || raster(&c.appearance.effects)
            || c.appearance.items.iter().any(|i| raster(i.effects()))
            || c.extras().mask.as_ref().is_some_and(|m| depends_on_document(&m.art));
    });
    depends
}

/// Does `n` hold type, in it or in the opacity masks of the objects in it?
pub(crate) fn holds_type(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= matches!(c.kind, NodeKind::Text(_)) || c.extras().mask.as_ref().is_some_and(|m| holds_type(&m.art)));
    holds
}

/// Does `n` hold a placed document, in it or in the opacity masks of the objects in it?
pub(crate) fn holds_placed_document(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| {
        holds |= matches!(c.kind, NodeKind::PlacedDocument(_)) || c.extras().mask.as_ref().is_some_and(|m| holds_placed_document(&m.art))
    });
    holds
}

/// Does `n` hold a visible Pathfinder operation or a compound shape? Its viewport bounds can include
/// unpainted result geometry that effect and export measurements omit.
pub(crate) fn holds_pathfinder(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= effects::has_pathfinder(c));
    holds
}

/// Is `n` a symbol instance, or does it hold one? Its cull bounds measure the instance by its
/// symbol's art.
pub(crate) fn holds_instance(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
    holds
}

/// Does `n` hold type with an inline graphic, which draws the art of a symbol?
pub(crate) fn holds_inline_graphic(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some())));
    holds
}

/// Does `n` hold a brushed stroke, on an object or on the type path of type?
pub(crate) fn holds_brushed_stroke(n: &Node) -> bool {
    let brushed = |a: &vectorcraft_doc::Appearance| a.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()));
    let mut holds = false;
    n.walk(&mut |c| {
        holds |= brushed(&c.appearance) || matches!(&c.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(brushed));
    });
    holds
}

/// Is `a` left out of a frame `doc` draws with `opts`, before any culling: hidden, a template or
/// guide the view hides, a ruler guide (the canvas draws those), drawn hidden, or the instance its
/// symbol is being edited from?
pub(crate) fn left_out(opts: &crate::RenderOptions, doc: &vectorcraft_doc::Document, a: &Node) -> bool {
    copy_left_out(opts, a) || opts.hidden.contains(&a.id) || edited_instance(opts, doc, a.id)
}

/// [`left_out`] for `a` in a copy of a Repeat, whose ids are not those of the objects it copies.
fn copy_left_out(opts: &crate::RenderOptions, a: &Node) -> bool {
    !a.visible || a.is_ruler_guide() || crate::view_items::ViewItems::left_out(opts).hold(a)
}

/// Where an object is drawn, which decides what a frame leaves out of it ([`draws_symbol`]).
#[derive(Clone, Copy, PartialEq)]
enum DrawnIn {
    /// Its own place.
    Place,
    /// The copies of a Repeat.
    Copies,
    /// The steps of a blend with at least two keys, which can show its hidden keys and what is hidden
    /// in them.
    Steps,
}

/// Does `n`, when a frame `doc` draws with `opts` draws it, show the art of a symbol whose name `is`
/// accepts, as an instance or in type? What the frame leaves out in `n` ([`left_out`]) does not count,
/// with the exceptions of [`DrawnIn`]. Symbols in opacity masks do not count: a mask paints nothing
/// outside the object it masks.
pub(crate) fn draws_symbol(opts: &crate::RenderOptions, doc: &Document, n: &Node, is: &impl Fn(&str) -> bool) -> bool {
    draws_symbol_in(opts, doc, n, DrawnIn::Place, is)
}

/// [`draws_symbol`] for `n` drawn in `drawn`.
fn draws_symbol_in(opts: &crate::RenderOptions, doc: &Document, n: &Node, drawn: DrawnIn, is: &impl Fn(&str) -> bool) -> bool {
    let drawn = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => return is(symbol),
        NodeKind::Text(t) => return t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|g| is(&g.symbol)),
        NodeKind::Blend { children, .. } if children.len() > 1 => DrawnIn::Steps,
        NodeKind::Repeat(_) if drawn != DrawnIn::Steps => DrawnIn::Copies,
        _ => drawn,
    };
    let draws = |c: &Arc<Node>| {
        let out = match drawn {
            DrawnIn::Place => left_out(opts, doc, c),
            DrawnIn::Copies => copy_left_out(opts, c),
            DrawnIn::Steps => false,
        };
        !out && draws_symbol_in(opts, doc, c, drawn, is)
    };
    let mut found = n.children().into_iter().flatten().filter(|c| draws(c)).peekable();
    let NodeKind::Repeat(r) = &n.kind else { return found.peek().is_some() };
    if found.peek().is_none() {
        return false;
    }
    // A Template draws only the sources that share a name with an area. Each source is walked at most
    // once, up to the first match.
    let art: std::collections::HashSet<_> = r.drawn_art(Some(doc)).iter().map(Arc::as_ptr).collect();
    found.any(|c| art.contains(&Arc::as_ptr(c)))
}

/// Symbol editing mode on screen: is `id` the instance editing was entered from, which is not drawn
/// (with its masks and effects), since the editing layer holds a copy of its art in its place?
fn edited_instance(opts: &crate::RenderOptions, doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> bool {
    opts.isolated.is_some() && doc.symbol_edit.as_ref().is_some_and(|e| e.instance == Some(id))
}

/// Does [`crate::Renderer::bounds_of`] measure `n` by the 3D art the renderer draws and keeps for
/// it: a Revolve, Extrude & Bevel, Inflate or Rotate without Crop Marks or Vector Halftone, which
/// draw other art?
pub(crate) fn measures_three_d(n: &Node) -> bool {
    (effects::has_revolve(n) || effects::has_solid(n)) && !effects::has_crop_marks(n) && !effects::addons::halftone::has_halftone(n)
}

/// Does `n` hold type whose type path, drawn behind the characters, has a 3D effect that
/// [`measures_three_d`] would measure on a path?
pub(crate) fn holds_type_path_three_d(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| holds |= type_path_with_effects(c).is_some_and(|p| measures_three_d(&p)));
    holds
}

/// The type path `n` draws behind its characters, as a path ([`Node::type_path_shape`]), when
/// `n` is type whose type path has effects; `None` otherwise, without building its geometry.
fn type_path_with_effects(n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let a = t.type_path_appearance()?;
    (!a.effects.is_empty() || a.items.iter().any(|i| !i.effects().is_empty())).then(|| n.type_path_shape()).flatten()
}

/// Does `n` hold an object that [`crate::Renderer::bounds_of`] measures by its 3D effect's art
/// ([`measures_three_d`])?
pub(crate) fn holds_measured_three_d(n: &Node) -> bool {
    measures_three_d(n) || n.children().is_some_and(|c| c.iter().any(|c| holds_measured_three_d(c)))
}

/// Does `n` hold an object with a visible plug-in effect ([`effects::has_plugin_effect`]), in it,
/// on the type path of type in it, or in the opacity masks of the objects in it?
pub(crate) fn holds_plugin_effect(n: &Node) -> bool {
    let mut holds = false;
    n.walk(&mut |c| {
        holds |= effects::has_plugin_effect(c)
            || type_path_with_effects(c).is_some_and(|p| effects::has_plugin_effect(&p))
            || c.extras().mask.as_ref().is_some_and(|m| holds_plugin_effect(&m.art));
    });
    holds
}

/// Does `doc` draw a plug-in effect, so that installing or removing a plug-in
/// ([`effects::plugin_revision`]) can change how it draws? It does when an object in its layers, in
/// the art of its symbols or patterns, or in the art of its brushes holds one ([`holds_plugin_effect`])
/// or holds a placed document ([`holds_placed_document`]), whose file's art can have one.
pub fn draws_plugin_effects(doc: &Document) -> bool {
    any_art(doc, |a| holds_plugin_effect(a) || holds_placed_document(a))
}

/// Does `doc` draw type, so that a change of the fonts or the hyphenation exceptions
/// ([`vectorcraft_text::layout_inputs`]) can change how it draws? It does when an object in its
/// layers, in the art of its symbols or patterns, or in the art of its brushes holds type
/// ([`holds_type`]) or holds a placed document, whose file's art can hold type.
pub(crate) fn draws_type(doc: &Document) -> bool {
    any_art(doc, |a| holds_type(a) || holds_placed_document(a))
}

/// Does `doc` show a placed document ([`holds_placed_document`]), in its layers, in the art of its
/// symbols or patterns, or in the art of its brushes? Such a document draws its file's art, which
/// can have plug-in effects and type.
pub fn draws_placed_documents(doc: &Document) -> bool {
    any_art(doc, holds_placed_document)
}

/// Is `holds` true of an object in `doc`'s layers, in the art of its symbols or patterns, or in the
/// art of its brushes?
fn any_art(doc: &Document, holds: impl Fn(&Node) -> bool) -> bool {
    let symbols = doc.symbols.iter().map(|s| &s.art);
    let patterns = doc.patterns.iter().flat_map(|p| &p.art);
    doc.layers.iter().chain(symbols).chain(patterns).any(|a| holds(a))
        || vectorcraft_brush::library(doc).iter().any(|b| b.art().into_iter().any(&holds))
}

/// A symbol instance's stain ([`vectorcraft_brush::stain`]) as bits for a cache key: its color
/// model, the color's components and the amount (all 0 without a stain).
pub(crate) fn stain_bits(stain: Option<(vectorcraft_color::Color, f32)>) -> [u32; 6] {
    use vectorcraft_color::Color;
    let Some((color, amount)) = stain else { return [0; 6] };
    let (model, [p, q, r, s]) = match color {
        Color::Rgb { r, g, b } => (1, [r, g, b, 0.0]),
        Color::Cmyk { c, m, y, k } => (2, [c, m, y, k]),
        Color::Gray { k } => (3, [k, 0.0, 0.0, 0.0]),
        Color::Lab { l, a, b } => (4, [l, a, b, 0.0]),
    };
    [model, p.to_bits(), q.to_bits(), r.to_bits(), s.to_bits(), amount.to_bits()]
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::{Color, Paint};

    use super::*;

    /// Area type whose type path has a 3D effect holds 3D art for culling, directly and in a group,
    /// and not when it has no 3D effect or is in perspective, where the type path doesn't draw.
    #[test]
    fn a_type_paths_3d_effect_counts_as_3d_art() {
        let area = |three_d: bool, perspective: bool| {
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Hi", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            let mut ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let id = if three_d { "threeD.revolve" } else { "stylize.dropShadow" };
            ap.effects.push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
            t.type_path_paint = Some(Box::new(ap));
            let mut n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)));
            if perspective {
                n.extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
            }
            n
        };
        assert!(holds_type_path_three_d(&area(true, false)));
        let group = Node::group(vectorcraft_doc::NodeId(2), vec![Arc::new(area(true, false))]);
        assert!(holds_type_path_three_d(&group));
        assert!(!holds_type_path_three_d(&area(false, false)));
        assert!(!holds_type_path_three_d(&area(true, true)));
        assert!(!measures_three_d(&area(true, false)), "the type object itself has no 3D effect");
    }

    /// Type, effects and blend modes keep an object a plain leaf. An inline graphic, a pattern, a
    /// mask or a symbol on a 3D surface doesn't: each draws art that can hold a knockout group.
    #[test]
    fn a_plain_leaf_draws_no_other_art_of_the_document() {
        use vectorcraft_doc::text::{InlineArt, TextRun};
        type Change = fn(&mut Node);

        let text = || {
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Hi", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let path = || {
            let paint = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(vectorcraft_doc::NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)), paint)
        };
        fn pattern() -> Paint {
            Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY }
        }
        fn of_type(n: &mut Node) -> &mut vectorcraft_doc::TextObject {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t
        }
        fn effect(n: &mut Node, id: &str, params: serde_json::Value) {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        }

        let shadow: Change = |n| effect(n, "stylize.dropShadow", serde_json::json!({}));
        let revolve: Change = |n| effect(n, effects::REVOLVE, serde_json::json!({}));
        let blend: Change = |n| {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::WHITE));
            fill.blend = vectorcraft_color::BlendMode::Multiply;
            n.appearance.items.push(AppearanceItem::Fill(fill));
        };
        for plain in [blend, shadow, revolve] {
            for mut n in [text(), path()] {
                plain(&mut n);
                assert!(plain_leaf(&n), "{n:?}");
                assert!(draws_only_leaves(&Node::group(vectorcraft_doc::NodeId(2), vec![Arc::new(n)])));
            }
        }
        let label: Change = |n| effect(n, effects::REVOLVE, serde_json::json!({ "graphics": [{ "symbol": "Label" }] }));
        let masked: Change = |n| n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(n.clone(), true)));
        for other in [label, masked] {
            for mut n in [text(), path()] {
                other(&mut n);
                assert!(!plain_leaf(&n), "{n:?}");
            }
        }
        let inline: Change = |n| {
            let art = InlineArt { symbol: "Label".into(), scale: 1.0, baseline_shift: 0.0, bounds: None };
            of_type(n).runs.push(TextRun::inline(art, Default::default()));
        };
        let characters: Change = |n| of_type(n).runs[0].style.fill = pattern();
        let type_path: Change = |n| of_type(n).type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(pattern(), Paint::None, 0.0)));
        for other in [inline, characters, type_path] {
            let mut n = text();
            other(&mut n);
            assert!(!plain_leaf(&n), "{n:?}");
        }
        let mut patterned = path();
        patterned.appearance = vectorcraft_doc::Appearance::basic(pattern(), Paint::None, 0.0).into();
        assert!(!plain_leaf(&patterned));
        let instance = Node::new(vectorcraft_doc::NodeId(1), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
        assert!(!plain_leaf(&instance));
    }

    /// A plug-in effect on a type path makes the type hold a plug-in effect, so a plug-in change
    /// measures it again; the same type without it does not.
    #[test]
    fn a_type_paths_plugin_effect_counts_as_a_plugin_effect() {
        for plugin in [true, false] {
            let mut t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Hi", Default::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 30.0)) };
            let mut ap = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let id = if plugin { vectorcraft_plugins::effect::effect_id("example") } else { "stylize.dropShadow".into() };
            ap.effects.push(vectorcraft_doc::Effect { id, params: serde_json::json!({}), visible: true });
            t.type_path_paint = Some(Box::new(ap));
            let n = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)));
            assert!(!effects::has_plugin_effect(&n), "the type object itself has no plug-in effect");
            assert_eq!(holds_plugin_effect(&n), plugin);
        }
    }
}
