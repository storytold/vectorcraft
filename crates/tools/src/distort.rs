//! Distortion tools: Width (Shift+W), the Liquify family (Warp Shift+R, Twirl, Pucker, Bloat,
//! Scallop, Crystallize, Wrinkle), Puppet Warp, Perspective Grid (Shift+P) and Perspective
//! Selection (Shift+V).
//!
//! Like every tool they only emit actions. The geometry kernels the engine commands run live here
//! too (so tools, engine and tests share one implementation):
//! - [`liquify`]: deterministic brush deformation of anchors and handles with adaptive subdivision;
//! - [`arap`]: As-Rigid-As-Possible mesh deformation (Igarashi, Moscovich & Hughes 2005) with a
//!   small banded Cholesky solver;
//! - [`perspective`]: the perspective grid model (one/two/three-point) and plane homographies;
//! - [`pathutil`]: arc-length helpers for width points.

pub mod arap;
pub mod liquify;
pub mod pathutil;
pub mod perspective;
mod puppet;
mod width;

use std::sync::Arc;

use craft_geom::{Homography, Point, Rect};
use vectorcraft_doc::{Document, Node, NodeKind, SymbolBoxes};

use crate::Tool;

pub use liquify::LiquifyTool;
pub use perspective::{PerspectiveGridTool, PerspectiveSelectionTool};
pub use puppet::{PinSet, PuppetWarpTool, mesh_for, mesh_input, rest_and_pins, warp_from_rest};
pub use width::{KEEPS_SIZE, WidthTool, closed_stroke, has_closed_subpath, runs_round, smooth_closed_start, stroke_owner};

/// Create a distortion tool by id (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    Some(match id {
        "width" => Box::new(WidthTool::default()),
        "warp" | "twirl" | "pucker" | "bloat" | "scallop" | "crystallize" | "wrinkle" => Box::new(LiquifyTool::new(id)),
        "puppetWarp" => Box::new(PuppetWarpTool::default()),
        "perspectiveGrid" => Box::new(PerspectiveGridTool::default()),
        "perspectiveSelection" => Box::new(PerspectiveSelectionTool::default()),
        _ => return None,
    })
}

/// Apply a point map to every anchor and handle of `n` and its descendants. Gradients (pinned
/// first if unplaced) follow the map's affine approximation at their centre; objects without
/// editable points (text, images, symbols, meshes, live objects) get the approximation at their
/// centre. Live shapes become plain paths.
pub fn warp_node_with(n: &mut Node, f: &dyn Fn(Point) -> Point) {
    warp_node(n, f, None, None);
}

/// [`warp_node_with`] for the projective map `h` (perspective): type and symbol instances keep
/// their flat art and are drawn through `h` (composed with the projection they had). Returns
/// `false`, and leaves `n` as it is, when the projection of a type or symbol instance in `n` would
/// have an entry that is not finite.
pub fn project_node(n: &mut Node, h: &Homography) -> bool {
    project_node_with(n, h, None)
}

/// [`project_node`] with the symbol instances in `n` measured by their symbols' art from `symbols`:
/// a live object that holds instances gets the map's approximation at the centre of its art.
pub fn project_node_with(n: &mut Node, h: &Homography, symbols: Option<&SymbolBoxes>) -> bool {
    if !projects_finitely(n, h) {
        return false;
    }
    warp_node(n, &|p| h.apply(p).unwrap_or(p), Some(h), symbols);
    true
}

/// Whether every type and symbol instance that [`project_node`] reaches in `n` keeps a projection
/// whose entries are all finite.
fn projects_finitely(n: &Node, h: &Homography) -> bool {
    match &n.kind {
        NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => {
            let had = n.extras().perspective.as_deref().and_then(|p| p.homography()).unwrap_or(Homography::IDENTITY);
            h.checked_then_after(&had).is_some()
        }
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Blend { children, .. } => children.iter().all(|c| projects_finitely(c, h)),
        _ => true,
    }
}

/// The geometric bounds of `n` for an edit in perspective: each symbol instance in it is measured by
/// its art from `symbols`, or as [`Node::geometric_bounds`] measures it when its projection puts part
/// of its art behind the viewer.
pub fn bounds_in_perspective(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    bounds_without_art(n, symbols, &|c| is_behind(c, symbols))
}

/// [`bounds_in_perspective`] that also measures an instance as [`Node::geometric_bounds`] does when `h`
/// maps part of its art beyond the horizon.
fn bounds_before_horizon(n: &Node, symbols: &SymbolBoxes, h: &Homography) -> Option<Rect> {
    let is_past = |c: &Node| {
        matches!(c.kind, NodeKind::SymbolInstance { .. })
            && c.projected_corners(symbols).is_none_or(|corners| corners.into_iter().any(|p| h.apply(p).is_none()))
    };
    bounds_without_art(n, symbols, &is_past)
}

/// The geometric bounds of `n` with each symbol instance in it measured by its art from `symbols`, or as
/// [`Node::geometric_bounds`] measures it where `left_out` holds for it.
fn bounds_without_art(n: &Node, symbols: &SymbolBoxes, left_out: &dyn Fn(&Node) -> bool) -> Option<Rect> {
    let mut any = false;
    n.walk(&mut |c| any |= left_out(c));
    if !any {
        return n.geometric_bounds_with(symbols);
    }
    // An instance of a symbol the document does not have is measured as `Node::geometric_bounds`
    // measures every instance.
    let mut missing = String::from("?");
    while symbols.symbol(&missing).is_some() {
        missing.push('?');
    }
    let mut n = n.clone();
    leave_out_art(&mut n, left_out, &missing, symbols.document());
    n.geometric_bounds_with(symbols)
}

/// Whether `n` is a symbol instance whose projection puts part of its art behind the viewer.
fn is_behind(n: &Node, symbols: &SymbolBoxes) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.projection().is_some() && n.projected_corners(symbols).is_none()
}

/// Makes the symbol instances in `n` that `left_out` holds for instances of the symbol `missing`. They
/// keep the name that a Repeater's template in `doc` finds them by, an instance of a symbol's variant
/// the symbol's.
fn leave_out_art(n: &mut Node, left_out: &dyn Fn(&Node) -> bool, missing: &str, doc: &Document) {
    if left_out(n) {
        n.name = vectorcraft_doc::repeater_template::template_name_in(n, Some(doc)).map(str::to_string);
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = missing.into();
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        leave_out_art(Arc::make_mut(c), left_out, missing, doc);
    }
}

/// Visits `n` and its descendants as [`Node::walk`] does, without the content of envelopes. An
/// envelope draws its content squeezed into its own shape, away from where the content is stored.
fn walk_outside_envelopes(n: &Node, f: &mut dyn FnMut(&Node)) {
    f(n);
    if !matches!(n.kind, NodeKind::Envelope { .. }) {
        for c in n.children().into_iter().flatten() {
            walk_outside_envelopes(c, f);
        }
    }
}

/// [`bounds_in_perspective`] when `symbols` is given, else [`Node::geometric_bounds`].
fn bounds_in(n: &Node, symbols: Option<&SymbolBoxes>) -> Option<Rect> {
    match symbols {
        Some(symbols) => bounds_in_perspective(n, symbols),
        None => n.geometric_bounds(),
    }
}

fn warp_node(n: &mut Node, f: &dyn Fn(Point) -> Point, h: Option<&Homography>, symbols: Option<&SymbolBoxes>) {
    if let Some(h) = h
        && matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })
    {
        let mut extras = n.extras_mut();
        let rec = extras.perspective.get_or_insert_with(Default::default);
        let had = rec.homography().unwrap_or(Homography::IDENTITY);
        if let Some(c) = h.checked_then_after(&had) {
            rec.projection = Some(c.to_array());
        }
        return;
    }
    let bounds = bounds_in(n, symbols);
    // Finite-difference step: 5% of the object (at least half a point).
    let eps = bounds.map_or(0.5, |b| (b.width().max(b.height()) * 0.05).max(0.5));
    n.pin_gradients();
    match &mut n.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None;
            for sp in &mut path.subpaths {
                for a in &mut sp.anchors {
                    a.p = f(a.p);
                    a.h_in = f(a.h_in);
                    a.h_out = f(a.h_out);
                }
            }
        }
        NodeKind::Layer { children, .. }
        | NodeKind::Group { children, .. }
        | NodeKind::Compound { children, .. }
        | NodeKind::Blend { children, .. } => {
            for c in children.iter_mut() {
                warp_node(Arc::make_mut(c), f, h, symbols);
            }
        }
        _ => {
            if let Some(b) = bounds {
                n.transform(affine_near(f, b.center(), eps), false);
            }
            return;
        }
    }
    n.appearance.warp_gradients(&|p| affine_near(f, p, eps));
}

pub use vectorcraft_doc::live::affine_near;

/// Every anchor and handle position in `n` (for meshes and bounds).
pub fn collect_points(n: &Node, out: &mut Vec<Point>) {
    collect_points_with(n, None, out);
}

/// [`collect_points`] with symbol instances measured by their symbols' art when `symbols` is given:
/// the four corners of the box each instance is drawn in ([`Node::projected_corners`]), or the
/// corners [`collect_points`] gives when the instance's projection puts part of that box behind the
/// viewer. The content of an envelope then gives no points, only the corners of the envelope's box.
pub fn collect_points_with(n: &Node, symbols: Option<&SymbolBoxes>, out: &mut Vec<Point>) {
    let mut collect = |c: &Node| match &c.kind {
        NodeKind::Path { path, .. } => {
            for sp in &path.subpaths {
                for a in &sp.anchors {
                    out.extend([a.p, a.h_in, a.h_out]);
                }
            }
        }
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Blend { .. } => {}
        NodeKind::SymbolInstance { .. } => {
            if let Some(corners) = symbols.and_then(|symbols| c.projected_corners(symbols)) {
                out.extend(corners);
            } else if let Some(b) = c.geometric_bounds() {
                out.extend([Point::new(b.x0, b.y0), Point::new(b.x1, b.y1)]);
            }
        }
        NodeKind::Envelope { .. } => {
            if let Some(b) = c.geometric_bounds() {
                out.extend([(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)].map(Point::from));
            }
        }
        _ => {
            if let Some(b) = bounds_in(c, symbols) {
                out.extend([Point::new(b.x0, b.y0), Point::new(b.x1, b.y1)]);
            }
        }
    };
    match symbols {
        Some(_) => walk_outside_envelopes(n, &mut collect),
        None => n.walk(&mut collect),
    }
}

/// Selection blue used by the distortion tool overlays.
pub(crate) const BLUE: [u8; 3] = [0x4a, 0x7c, 0xff];

/// A small diamond polygon at `p` (half-diagonal `r`).
pub(crate) fn diamond(p: Point, r: f64) -> craft_geom::BezPath {
    crate::xform::polygon(&[Point::new(p.x, p.y - r), Point::new(p.x + r, p.y), Point::new(p.x, p.y + r), Point::new(p.x - r, p.y)], true)
}

/// A circle / ellipse outline for brush feedback.
pub(crate) fn ellipse_path(c: Point, rx: f64, ry: f64, angle_deg: f64) -> craft_geom::BezPath {
    use craft_geom::Shape;
    let e = craft_geom::kurbo::Ellipse::new(c, (rx.max(0.01), ry.max(0.01)), angle_deg.to_radians());
    e.to_path(0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, PathData, shapes};
    use vectorcraft_color::{Gradient, GradientPaint, Paint};
    use vectorcraft_doc::Appearance;

    #[test]
    fn create_covers_all_distort_tools() {
        for id in [
            "width",
            "warp",
            "twirl",
            "pucker",
            "bloat",
            "scallop",
            "crystallize",
            "wrinkle",
            "puppetWarp",
            "perspectiveGrid",
            "perspectiveSelection",
        ] {
            assert_eq!(create(id).map(|t| t.id()), Some(id));
        }
        assert!(create("pen").is_none());
    }

    /// Only the instance whose art is behind the viewer is measured as the 20 pt square. The instance
    /// beside it in a group is measured by its art.
    #[test]
    fn an_instance_behind_the_viewer_leaves_the_measure_of_the_others() {
        use vectorcraft_doc::Symbol;
        let mut d = Document::new(800.0, 600.0);
        // The symbol "?" has the name the measurement would give an instance without art.
        for (name, art) in [("Long", Rect::new(-10.0, -10.0, 300.0, 10.0)), ("?", Rect::new(40.0, 50.0, 80.0, 90.0))] {
            let art = Node::path(d.alloc_id(), shapes::rectangle(art), Appearance::default_art());
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let [mut behind, beside] =
            ["Long", "?"].map(|symbol| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }));
        // Points right of x = 100 are behind the viewer.
        let h = Homography::from_array([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.01, 0.0, 1.0]).unwrap();
        assert!(project_node(&mut behind, &h));
        let symbols = d.symbol_boxes();
        assert!(behind.projected_corners(&symbols).is_none());
        let square = behind.geometric_bounds().unwrap();
        assert_eq!(bounds_in_perspective(&behind, &symbols), Some(square));
        let want = square.union(Rect::new(40.0, 50.0, 80.0, 90.0));
        let group = Node::group(vectorcraft_doc::NodeId(900), vec![Arc::new(behind), Arc::new(beside)]);
        assert_eq!(bounds_in_perspective(&group, &symbols), Some(want));
        let nested = Node::group(vectorcraft_doc::NodeId(901), vec![Arc::new(group)]);
        assert_eq!(bounds_in_perspective(&nested, &symbols), Some(want));
    }

    /// An unnamed instance of a symbol's variant that is measured without its art keeps the name of the
    /// symbol, which a Repeater's template finds it by.
    #[test]
    fn an_instance_of_a_variant_left_out_keeps_the_name_of_its_symbol() {
        use vectorcraft_doc::{SYMBOL_VARIANTS, Symbol};
        let mut d = Document::new(800.0, 600.0);
        for name in ["Base", "Changed"] {
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            d.symbols.push(Symbol { dynamic: true, name: name.into(), art: Arc::new(art) });
        }
        d.unknown.insert(SYMBOL_VARIANTS.into(), serde_json::json!({"Changed": {"of": "Base", "swaps": []}}));
        let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Changed".into(), xf: Affine::IDENTITY });
        leave_out_art(&mut n, &|_| true, "?", &d);
        assert_eq!(n.name.as_deref(), Some("Base"));
    }

    /// An instance measured without its art keeps the name a Template Repeater matches it by: its own,
    /// else its symbol's, which for a variant is the name of the base symbol.
    #[test]
    fn an_instance_without_its_art_keeps_its_template_name() {
        use vectorcraft_doc::{Symbol, SymbolVariant};
        let mut d = Document::new(100.0, 100.0);
        for name in ["Card", "Card variant"] {
            let art = Node::group(d.alloc_id(), vec![]);
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        d.set_symbol_variant("Card variant", Some(&SymbolVariant { of: "Card".into(), swaps: vec![] }));
        for (symbol, own, want) in [("Card", None, "Card"), ("Card variant", None, "Card"), ("Card variant", Some("Ace"), "Ace")] {
            let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
            n.name = own.map(str::to_string);
            leave_out_art(&mut n, &|_| true, "?", &d);
            assert_eq!(n.name.as_deref(), Some(want), "{symbol} {own:?}");
            assert!(matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "?"));
        }
    }

    #[test]
    fn warp_node_maps_all_points_and_drops_live_shape() {
        let mut n = Node::path(vectorcraft_doc::NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        warp_node_with(&mut n, &|p| Point::new(p.x * 2.0, p.y + 1.0));
        let b = n.geometric_bounds().unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (0.0, 1.0, 20.0, 11.0));
        if let NodeKind::Path { live, .. } = &n.kind {
            assert!(live.is_none());
        }
        let _ = PathData::default();
    }

    #[test]
    fn warp_pins_and_maps_gradients_once() {
        let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let mut n =
            Node::path(vectorcraft_doc::NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(grad, Paint::None, 0.0));
        warp_node_with(&mut n, &|p| Point::new(p.x * 2.0, p.y + 1.0));
        let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!() };
        let geom = g.geom.expect("pinned before the warp");
        assert!(geom.start.distance(Point::new(0.0, 6.0)) < 1e-9 && geom.end.distance(Point::new(20.0, 6.0)) < 1e-9, "{geom:?}");
    }

    #[test]
    fn affine_near_recovers_affine_maps() {
        let a = Affine::new([2.0, 0.5, -0.3, 1.5, 10.0, -4.0]);
        let got = affine_near(&|p| a * p, Point::new(3.0, 7.0), 0.5);
        for (x, y) in a.as_coeffs().iter().zip(got.as_coeffs()) {
            assert!((x - y).abs() < 1e-9);
        }
    }
}
