use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft_geom::kurbo::{ParamCurve, ParamCurveDeriv};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Vec2};
use vectorcraft_brush::BrushLookup;
use vectorcraft_color::{GradientKind, Paint};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, TextObject};
use vectorcraft_render::effects;

/// The enclosed area and its center for closed vector artwork and outlined text. Unsupported
/// silhouettes fall back to the alignment bounds in the caller. Reuse `brushes` across the
/// objects measured in one command.
pub(super) fn of(doc: &Document, node: &Node, preview: bool, brushes: &BrushLookup) -> Option<(Point, f64)> {
    if preview && effects::preview::draws_geometry(&doc.symbol_boxes(), node) {
        return None;
    }
    let mut outlines = Outlines::new(brushes);
    let (inherited, contents_visible) = ancestor_paint(doc, node, brushes)?;
    collect(doc, node, inherited, contents_visible, &mut outlines)?;
    let mut shapes = outlines.shapes;
    let bounds = shapes.iter().filter_map(|(path, _)| path.bounds()).reduce(|a, b| a.union(b))?;
    let origin = bounds.center();
    for (path, _) in &mut shapes {
        path.transform(Affine::translate(-origin.to_vec2()));
    }
    let outline = match shapes.as_slice() {
        [(path, rule)] => craft_pathops::try_normalize(path, *rule).ok()?,
        _ => {
            let fills: Vec<_> = shapes.iter().map(|(path, rule)| (path, *rule)).collect();
            craft_pathops::try_unite_all(&fills).ok()?
        }
    };
    let (area, moment) = moments(&outline);
    let minimum = 64.0 * f64::EPSILON * bounds.area();
    if !area.is_finite() || area.abs() <= minimum {
        return None;
    }
    let center = origin + moment / area;
    center.is_finite().then_some((center, area.abs()))
}

/// Coincident members with the same fill rule enter the union once. Keep first-seen order
/// and check equality on hash collisions.
struct Outlines<'a> {
    shapes: Vec<(PathData, FillRule)>,
    indices: HashMap<(FillRule, u64), Vec<usize>>,
    brushes: &'a BrushLookup,
}

impl<'a> Outlines<'a> {
    fn new(brushes: &'a BrushLookup) -> Self {
        Self { shapes: Vec::new(), indices: HashMap::new(), brushes }
    }

    fn insert(&mut self, path: PathData, rule: FillRule) {
        if path.is_empty() {
            return;
        }
        let indices = self.indices.entry((rule, outline_hash(&path))).or_default();
        if indices.iter().any(|&index| self.shapes[index].0 == path) {
            return;
        }
        indices.push(self.shapes.len());
        self.shapes.push((path, rule));
    }
}

fn outline_hash(path: &PathData) -> u64 {
    let mut hash = DefaultHasher::new();
    for subpath in &path.subpaths {
        subpath.closed.hash(&mut hash);
        subpath.anchors.len().hash(&mut hash);
        for anchor in &subpath.anchors {
            anchor.kind.hash(&mut hash);
            for point in [anchor.p, anchor.h_in, anchor.h_out] {
                // Path equality treats signed zeros as equal.
                for coord in [point.x, point.y] {
                    (if coord == 0.0 { 0 } else { coord.to_bits() }).hash(&mut hash);
                }
            }
        }
    }
    hash.finish()
}

/// Fill covers open subpaths too, so it takes precedence over stroke for enclosed area.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Coverage {
    None,
    Stroke,
    Fill,
}

fn paint_can_draw(paint: &Paint) -> bool {
    match paint {
        Paint::None => false,
        Paint::Solid { .. } | Paint::Pattern { .. } => true,
        Paint::Gradient(g) => {
            if g.gradient.kind == GradientKind::Freeform
                && let Some(f) = g.freeform.as_ref().filter(|f| !f.points.is_empty())
            {
                f.points.iter().any(|p| p.opacity > 0.0)
            } else {
                g.gradient.stops.iter().any(|s| s.opacity > 0.0)
            }
        }
    }
}

fn coverage(doc: &Document, node: &Node, brushes: &BrushLookup, inherited: Coverage) -> Coverage {
    if inherited == Coverage::Fill {
        return inherited;
    }
    let paints = || node.appearance.items.iter().filter(|item| item.opacity() > 0.0 && effects::paints(item));
    let mut coverage = inherited;
    for item in paints().filter(|item| paint_can_draw(item.paint())) {
        if item.is_fill() {
            return Coverage::Fill;
        }
        coverage = Coverage::Stroke;
    }
    // Resolving a brush can load its library. Only try brushes when the paint alone gives no coverage.
    if coverage == Coverage::None
        && paints().any(|item| matches!(item, AppearanceItem::Stroke(stroke) if stroke.brush.is_some() && brush_draws(doc, stroke, brushes)))
    {
        return Coverage::Stroke;
    }
    coverage
}

fn brush_draws(doc: &Document, stroke: &vectorcraft_doc::StrokeLayer, brushes: &BrushLookup) -> bool {
    let brush = brushes.stroke(doc, stroke);
    #[cfg(test)]
    tests::record_brush(brush.as_ref());
    brush.is_some()
}

fn has_unsupported_silhouette(node: &Node) -> bool {
    node.extras().mask.as_ref().is_some_and(|mask| !mask.disabled) || node.extras().perspective.is_some()
}

/// Group and layer appearance covers member geometry independently of the member's own
/// appearance. A zero-opacity container suppresses its contents, while paint higher in the tree
/// can still cover their geometry. A clip, Pathfinder effect, active opacity mask or perspective
/// stops inherited paint at that ancestor. Paint deeper in the tree can still contribute.
fn ancestor_paint(doc: &Document, node: &Node, brushes: &BrushLookup) -> Option<(Coverage, bool)> {
    let path = doc.index_path(node.id)?;
    let (_, ancestors) = path.split_last()?;
    let mut children = doc.children(None)?;
    let mut inherited = Coverage::None;
    let mut contents_visible = true;
    for &index in ancestors {
        let parent = children.get(index)?;
        if !parent.visible {
            return None;
        }
        contents_visible &= parent.opacity > 0.0;
        if !matches!(parent.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. })
            || effects::has_pathfinder(parent)
            || has_unsupported_silhouette(parent)
        {
            inherited = Coverage::None;
        } else if contents_visible {
            inherited = coverage(doc, parent, brushes, inherited);
        }
        children = parent.children()?;
    }
    Some((inherited, contents_visible))
}

fn collect(doc: &Document, node: &Node, inherited: Coverage, contents_visible: bool, outlines: &mut Outlines) -> Option<()> {
    if !node.visible || node.is_guide() {
        return Some(());
    }
    let draws_contents = contents_visible && node.opacity > 0.0;
    if !draws_contents && inherited == Coverage::None {
        return Some(());
    }
    if draws_contents && has_unsupported_silhouette(node) {
        return None;
    }
    let paint = if draws_contents { coverage(doc, node, outlines.brushes, inherited) } else { inherited };
    let (path, rule) = match &node.kind {
        NodeKind::Group { .. } if node.is_compound_shape() => {
            if paint == Coverage::None {
                return Some(());
            }
            let hook = |member: &Node| effects::outline_object(Some(doc), member);
            let area = effects::compound_shape_area(Some(doc), node, Some(&hook))?;
            (area, FillRule::NonZero)
        }
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
            return children.iter().try_for_each(|child| collect(doc, child, paint, draws_contents, outlines));
        }
        NodeKind::Text(text) => (painted_glyphs(text, paint), FillRule::NonZero),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            if paint == Coverage::None {
                return Some(());
            }
            let (mut path, rule) = crate::cmd::pathops::node_path(node)?;
            keep_enclosed(&mut path, paint);
            (path, rule)
        }
        _ if draws_contents => return None,
        _ => {
            // An ancestor can still paint this outline through a container at zero opacity.
            let container = Node::group(node.id, vec![Arc::new(node.clone())]);
            for (mut path, rule) in effects::member_shapes(Some(doc), &container) {
                keep_enclosed(&mut path, inherited);
                outlines.insert(path, rule);
            }
            return Some(());
        }
    };
    outlines.insert(path, rule);
    Some(())
}

fn keep_enclosed(path: &mut PathData, paint: Coverage) {
    if paint == Coverage::Stroke {
        path.subpaths.retain(|subpath| subpath.closed);
    }
}

/// Object or ancestor paint covers the entire outline. Character paint is local to its run.
fn painted_glyphs(text: &TextObject, paint: Coverage) -> PathData {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
    let runs: Vec<_> = if paint == Coverage::None {
        text.runs
            .iter()
            .map(|run| {
                let style = &run.style;
                paint_can_draw(&style.fill) || (style.has_stroke() && paint_can_draw(&style.stroke))
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut outline = BezPath::new();
    for glyph in layout.glyphs.iter().chain(&layout.ruby) {
        if paint != Coverage::None || runs.get(glyph.run) == Some(&true) {
            outline.extend(glyph.outline.iter());
        }
    }
    PathData::from_bezpath(&outline).transformed(text.xf)
}

/// Green's theorem gives the signed area and its first moments from the boundary. Five-point
/// Gauss–Legendre quadrature integrates the resulting polynomials exactly for cubic Béziers.
fn moments(path: &PathData) -> (f64, Vec2) {
    const SAMPLES: [(f64, f64); 5] = [
        (-0.906_179_845_938_664, 0.236_926_885_056_189),
        (-0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.0, 0.568_888_888_888_889),
        (0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.906_179_845_938_664, 0.236_926_885_056_189),
    ];
    let (mut area, mut moment) = (0.0, Vec2::ZERO);
    for segment in path.to_bezpath().segments() {
        let curve = segment.to_cubic();
        let derivative = curve.deriv();
        for (sample, weight) in SAMPLES {
            let t = (1.0 + sample) * 0.5;
            let p = curve.eval(t);
            let v = derivative.eval(t);
            area += weight * p.x * v.y * 0.5;
            moment += Vec2::new(p.x * p.x * v.y, -p.y * p.y * v.x) * (weight * 0.25);
        }
    }
    (area, moment)
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;
    use vectorcraft_brush::Brush;
    use vectorcraft_color::{Color, Gradient, GradientPaint};
    use vectorcraft_doc::{Appearance, CharStyle, NodeId, StrokeLayer};

    type BrushLog = Vec<Option<Arc<Brush>>>;

    thread_local! {
        // Retain the brush allocations during the test so pointer equality detects reuse even
        // when consecutive lookups would otherwise allocate at the same address.
        static RESOLVED_BRUSHES: std::cell::RefCell<Option<BrushLog>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn record_brush(brush: Option<&Arc<Brush>>) {
        RESOLVED_BRUSHES.with_borrow_mut(|log| {
            if let Some(log) = log {
                log.push(brush.cloned());
            }
        });
    }

    fn transparent_paint() -> Paint {
        let mut gradient = Gradient::default();
        for stop in &mut gradient.stops {
            stop.opacity = 0.0;
        }
        Paint::Gradient(Box::new(GradientPaint::new(gradient)))
    }

    #[test]
    fn optical_center_skips_brush_lookup_when_paint_covers_the_outline() {
        let doc = Document::new(100.0, 100.0);
        let mut node = Node::group(NodeId(1), Vec::new());
        let black = Paint::solid(Color::BLACK);
        node.appearance = Appearance::basic(black.clone(), transparent_paint(), 1.0).into();
        node.appearance.stroke_mut().unwrap().brush = Some("Tapered Stroke".into());
        let brushes = BrushLookup::default();
        for _ in 0..2 {
            RESOLVED_BRUSHES.set(Some(Vec::new()));
            let result = coverage(&doc, &node, &brushes, Coverage::None);
            let looked_up = RESOLVED_BRUSHES.take().unwrap();
            assert!(result == Coverage::Fill);
            assert!(looked_up.is_empty(), "a visible fill determines coverage in either paint order");
            node.appearance.items.reverse();
        }

        node.appearance.fill_mut().unwrap().opacity = 0.0;
        node.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black, 1.0)));
        RESOLVED_BRUSHES.set(Some(Vec::new()));
        let result = coverage(&doc, &node, &brushes, Coverage::None);
        let looked_up = RESOLVED_BRUSHES.take().unwrap();
        assert!(result == Coverage::Stroke);
        assert!(looked_up.is_empty(), "a painted stroke determines coverage when the fill has zero opacity");

        node.appearance.items.pop();
        RESOLVED_BRUSHES.set(Some(Vec::new()));
        let result = coverage(&doc, &node, &brushes, Coverage::Stroke);
        let looked_up = RESOLVED_BRUSHES.take().unwrap();
        assert!(result == Coverage::Stroke);
        assert!(looked_up.is_empty(), "an inherited stroke provides the same coverage as a local brush");

        RESOLVED_BRUSHES.set(Some(Vec::new()));
        let result = coverage(&doc, &node, &brushes, Coverage::None);
        let looked_up = RESOLVED_BRUSHES.take().unwrap();
        assert!(result == Coverage::Stroke);
        assert!(matches!(looked_up.as_slice(), [Some(_)]), "the brush supplies coverage when paint alone cannot");
    }

    #[test]
    fn optical_center_reuses_brushes_within_each_command() {
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        s.prefs.align_optical_centers = true;
        let brushes = vectorcraft_brush::library(&s.doc().unwrap().doc);
        vectorcraft_brush::store(Arc::make_mut(&mut s.doc_mut().unwrap().doc), &brushes);
        let transparent = transparent_paint();
        let mut ids = Vec::new();
        for (i, (brush, paint)) in [
            ("Tapered Stroke", transparent.clone()),
            ("Tapered Stroke", transparent.clone()),
            ("Tapered Stroke", transparent.clone()),
            ("Missing brush", transparent),
            ("Tapered Stroke", Paint::solid(Color::BLACK)),
        ]
        .into_iter()
        .enumerate()
        {
            let x = i * 100;
            let art = s.execute("path.create", &json!({"d": format!("M{x} 0 h60 l-60 90 Z")})).unwrap();
            let id = NodeId(art["id"].as_u64().unwrap());
            let node = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
            node.appearance.set_fill(Paint::None);
            node.appearance.set_stroke(paint);
            let stroke = node.appearance.stroke_mut().unwrap();
            stroke.width = 1.0;
            stroke.brush = Some(brush.into());
            ids.push(id.0);
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("select.key", &json!({"id": ids[2]})).unwrap();
        for (command, params) in
            [("object.align", json!({"horizontal": "center", "to": "key"})), ("object.distribute", json!({"horizontal": "center", "spacing": 100}))]
        {
            RESOLVED_BRUSHES.set(Some(Vec::new()));
            let result = s.execute(command, &params);
            let looked_up = RESOLVED_BRUSHES.take().unwrap();
            result.unwrap();
            assert_eq!(looked_up.iter().filter(|brush| brush.is_none()).count(), 1, "{command}: the unresolved brush falls back");
            let resolved: Vec<_> = looked_up.into_iter().flatten().collect();
            assert_eq!(resolved.len(), 3, "{command}: the opaque stroke needs no lookup");
            assert!(resolved.iter().all(|brush| Arc::ptr_eq(brush, &resolved[0])), "{command}: reloads the brush library");
            s.execute("edit.undo", &json!({})).unwrap();
        }
    }

    #[test]
    fn optical_center_outlines_nested_painted_text_once() {
        let text = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "Bent", CharStyle::default())))));
        let mut inner = Node::group(NodeId(2), vec![text]);
        inner.appearance = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0).into();
        let mut outer = Node::group(NodeId(3), vec![Arc::new(inner)]);
        outer.appearance = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 1.0).into();

        let doc = Document::new(100.0, 100.0);
        let brushes = BrushLookup::default();
        let mut outlines = Outlines::new(&brushes);
        let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
        collect(&doc, &outer, Coverage::None, true, &mut outlines).unwrap();
        let layouts = vectorcraft_text::test_fonts::layouts_on_this_thread() - before;
        assert_eq!(outlines.shapes.len(), 1, "the union receives the text once");
        assert_eq!(layouts, 1, "each text member needs one layout regardless of ancestor paint");
    }
}
