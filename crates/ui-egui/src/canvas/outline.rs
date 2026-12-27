use craft_geom::{BezPath, Point};
use egui::Color32;
use vectorcraft_doc::{Node, NodeKind, SymbolBoxes};
pub(super) use vectorcraft_tools::marks::ViewHides;
use vectorcraft_tools::marks::{is_linked, over_limit};

use super::VectorcraftApp;

pub(super) fn c32(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

/// What `app`'s view hides among a selected object's members.
pub(super) fn view_hides(app: &VectorcraftApp) -> ViewHides {
    ViewHides { templates: !app.ui.view.templates, guides: !app.ui.view.guides_shown() }
}

/// Outline of a node for highlighting (paths, compound children, area type frames, image bounds,
/// the box as drawn of type in perspective and of symbol instances, whose art `symbols` measures
/// ([`Node::drawn_corners`]); a clip group's clipping path only, as [`walk_drawn`] visits it,
/// without the members `hides` leaves out).
pub(super) fn node_outline(n: &Node, symbols: &SymbolBoxes, hides: ViewHides) -> BezPath {
    let mut bp = BezPath::new();
    walk_drawn(n, hides, &mut |c| match &c.kind {
        NodeKind::Path { path, .. } => bp.extend(path.to_bezpath()),
        // Area type shows its frame: the type area Direct Selection reshapes; type on a path its
        // path, which the selection tools' brackets sit on; point type shows its baseline(s).
        NodeKind::Text(t) => {
            if c.extras().perspective.is_none() {
                if let Some(path) = t.area_frame().or_else(|| t.type_path()) {
                    bp.extend(path.to_bezpath());
                } else if matches!(t.kind, vectorcraft_doc::TextKind::Point) {
                    for (a, b) in t.baselines() {
                        bp.move_to(t.xf * a);
                        bp.line_to(t.xf * b);
                    }
                }
            } else if let Some(q) = c.drawn_corners(symbols) {
                corners(&mut bp, q);
            }
        }
        // An image shows its frame, turned or distorted with it.
        NodeKind::Image(_) => {
            if let Some(frame) = c.image_frame() {
                bp.extend(frame);
            }
        }
        // A symbol instance shows its art's box, turned, skewed or in perspective with it.
        NodeKind::SymbolInstance { .. } => {
            if let Some(q) = c.drawn_corners(symbols) {
                corners(&mut bp, q);
            }
        }
        // A placed document shows its box, turned with it.
        NodeKind::PlacedDocument(p) => {
            let [a, b, c, d] = p.corners();
            bp.move_to(a);
            [b, c, d].into_iter().for_each(|q| bp.line_to(q));
            bp.close_path();
        }
        // A gradient mesh shows its mesh lines (#1111).
        NodeKind::Mesh(m) => bp.extend(m.lines().to_bezpath()),
        // An envelope shows its mesh (or top object), not its content.
        NodeKind::Envelope { .. } => {
            if let Some((lines, _)) = vectorcraft_doc::live::envelope_overlay(c) {
                bp.extend(lines.to_bezpath());
            }
        }
        _ => {}
    });
    bp
}

/// The lines that cross each linked image and placed document of `n` that [`walk_drawn`] visits,
/// from corner to corner of its frame or box (#9080), without the members `hides` leaves out. The
/// selection marks draw them; the hover highlight does not.
pub(super) fn linked_crosses(n: &Node, hides: ViewHides) -> BezPath {
    let mut bp = BezPath::new();
    walk_drawn(n, hides, &mut |c| match &c.kind {
        NodeKind::Image(_) if is_linked(c) => {
            if let Some(cross) = c.image_cross() {
                bp.extend(cross);
            }
        }
        NodeKind::PlacedDocument(p) => {
            let [tl, tr, br, bl] = p.corners();
            bp.move_to(tl);
            bp.line_to(br);
            bp.move_to(tr);
            bp.line_to(bl);
        }
        _ => {}
    });
    bp
}

/// Adds the closed outline through the four corners `q` to `bp`.
fn corners(bp: &mut BezPath, q: [Point; 4]) {
    let [a, b, c, d] = q;
    bp.move_to(a);
    [b, c, d].into_iter().for_each(|p| bp.line_to(p));
    bp.close_path();
}

/// The most points ([`over_limit`]) the selection's outlines, and the hover highlight, are
/// drawn for (its anchors have a lower limit, [`OVERLAY_MAX_EDIT_ANCHORS`]): an Image Trace of a
/// photo selects hundreds of thousands of paths at once, and selecting all of an opened PDF can
/// select as many type objects, images and gradient mesh pieces. Their outlines would make a mesh
/// larger than the GPU takes in one buffer (#525, #2460).
pub(super) const OVERLAY_MAX_ANCHORS: usize = 100_000;

/// The most points ([`over_limit`]) for which every anchor square and handle of the selection is
/// drawn; past it, only the anchors whose handles the tools drag are
/// ([`vectorcraft_tools::direct::marked_anchors`], which has the same limit). An
/// anchor's square and handles make a mesh many times larger than its stretch of outline: with the
/// Direct Selection tool, ungrouping all of an opened PDF selected some 50,000 anchors whose marks
/// were larger than the GPU takes in one buffer, which closed the app (#10697).
pub(super) const OVERLAY_MAX_EDIT_ANCHORS: usize = vectorcraft_tools::direct::MAX_MARKED_ANCHORS;

/// Whether `nodes` have more than [`OVERLAY_MAX_ANCHORS`] points to outline ([`over_limit`],
/// without the members `hides` leaves out).
pub(super) fn too_many_anchors<'a>(nodes: impl IntoIterator<Item = &'a Node>, hides: ViewHides) -> bool {
    over_limit(nodes, false, hides, OVERLAY_MAX_ANCHORS)
}

/// Whether `nodes` have more than [`OVERLAY_MAX_EDIT_ANCHORS`] points to mark with anchors
/// ([`over_limit`], without the members `hides` leaves out).
pub(super) fn too_many_to_mark_anchors<'a>(nodes: impl IntoIterator<Item = &'a Node>, hides: ViewHides) -> bool {
    over_limit(nodes, false, hides, OVERLAY_MAX_EDIT_ANCHORS)
}

/// Whether `nodes` have more than [`OVERLAY_MAX_ANCHORS`] points to outline and to cross where they
/// are linked images or placed documents ([`linked_crosses`]), as the selection marks draw them
/// without the members `hides` leaves out.
pub(super) fn too_many_marks<'a>(nodes: impl IntoIterator<Item = &'a Node>, hides: ViewHides) -> bool {
    over_limit(nodes, true, hides, OVERLAY_MAX_ANCHORS)
}

/// [`Node::walk`] over what a selection highlight shows: an envelope's content is left out (the
/// envelope shows its mesh instead), a clip group or clipping layer shows only its clipping path,
/// its first child, not the art the path clips (#2422), and hidden members
/// ([`Node::drawn_children`]) and the members `hides` leaves out are left out.
pub(super) fn walk_drawn<'a>(n: &'a Node, hides: ViewHides, f: &mut impl FnMut(&'a Node)) {
    f(n);
    if matches!(n.kind, NodeKind::Envelope { .. }) {
        return;
    }
    if n.clips() {
        if let Some(clip) = n.children().and_then(|children| children.first()) {
            walk_drawn(clip, hides, f);
        }
        return;
    }
    for c in hides.children(n) {
        walk_drawn(c, hides, f);
    }
}

/// The topmost editable object under document point `p` at `zoom`, as what is drawn there
/// ([`hit_with`]): a swatch or a symbol dropped on art.
pub(super) fn hit_at(app: &VectorcraftApp, p: Point, zoom: f64) -> Option<vectorcraft_doc::hit::Hit> {
    hit_with(app, p, zoom, vectorcraft_doc::hit::hit_test)
}

/// The topmost editable object under document point `p` at `zoom`, as the selection tools pick
/// it: [`hit_at`], and a clipping path on its outline before the art it clips
/// ([`vectorcraft_doc::hit::HitOptions::clip_outlines`]), and with Select Inside Unfilled Shapes on,
/// an unfilled closed path inside where nothing else is hit
/// ([`vectorcraft_doc::hit::HitOptions::unfilled_interiors`]). Object Highlighting and a
/// right-click's selection show and take what a click of those tools would, so a locked guide is
/// passed over. The session keeps the last hit, which the Selection tool's hover shares
/// ([`vectorcraft_engine::Session::selection_hit`]).
pub(super) fn selection_hit_at(app: &VectorcraftApp, p: Point, zoom: f64) -> Option<vectorcraft_doc::hit::Hit> {
    let unfilled_interiors = app.session.prefs.select_inside_unfilled_shapes;
    let painted_live_art_only = app.session.prefs.select_blends_and_envelopes_by_art;
    hit_with(app, p, zoom, |_, p, opt| {
        let skip_guides = opt.skip_guides || app.session.guides_locked();
        let opt = vectorcraft_doc::hit::HitOptions { clip_outlines: true, unfilled_interiors, painted_live_art_only, skip_guides, ..opt };
        app.session.selection_hit(p, opt, app.ui.view.smart_guides)
    })
}

/// `test` on the active document at document point `p`, with the options the selection tools hit
/// objects with at `zoom` (Selection & Anchor Display › Tolerance and Object Selection by Path Only,
/// Type › Type Object Selection by Path Only, isolation mode).
pub(super) fn hit_with<T>(
    app: &VectorcraftApp,
    p: Point,
    zoom: f64,
    test: impl FnOnce(&vectorcraft_doc::Document, Point, vectorcraft_doc::hit::HitOptions) -> Option<T>,
) -> Option<T> {
    let prefs = &app.session.prefs;
    let opt = vectorcraft_doc::hit::HitOptions {
        tol: prefs.selection_tolerance / zoom,
        outline: app.outline_view(),
        path_only: prefs.object_selection_by_path_only,
        type_path_only: prefs.type_selection_by_path_only,
        scope: app.session.active().and_then(|st| st.isolation),
        skip_guides: !app.ui.view.guides_shown(),
        ..Default::default()
    };
    test(&app.session.active()?.doc, p, opt)
}
