use std::sync::Arc;

use craft::behavior::CanvasView;
use craft::i18n::WordSet as _;
use craft::ui::bars::BarEdge;
use craft::ui::canvas::CanvasSpace;
use craft::ui::canvas_controls::{CanvasControlWords, TaskBar, TaskBarGrip, TaskBarHang};
use craft::ui::contract::{Bind, Gap};
use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::{Label, WordRows, WordsOverride, with_env};
use craft_geom::{Point, Rect};
use vectorcraft_doc::text::TextKind;
use vectorcraft_doc::{NodeKind, TextObject};
use vectorcraft_text::TextLayout;

use super::{Ui, VectorcraftApp, json};
use members::Picked;

pub(crate) mod members;

/// A memo of a check on the selection, kept for the document's `(uid, revision)`.
type Memo = Option<((u64, u64), bool)>;

/// An action of the bar: its label, icon, command and the command's params.
type Action = (&'static str, &'static str, &'static str, serde_json::Value);

/// What the Contextual Task Bar offers for the tool and selection in use.
pub(crate) struct Offer {
    /// The actions that show, after Bar Actions left any out.
    pub actions: Vec<Action>,
    /// Every action and chip offered, before Bar Actions left any out, for More › Bar Actions: each one's name,
    /// its id in [`TASK_BAR_ACTIONS`] or [`TASK_BAR_CHIPS`] (none: Bar Actions cannot turn it off) and whether it shows.
    pub listed: Vec<(&'static str, Option<&'static str>, bool)>,
    /// The chips that show, after the action chips Bar Actions left out.
    pub chips: Vec<Chip>,
    /// Whether the bar shows the font family, font style and Font Size controls.
    pub fonts: bool,
    /// The Smooth tool's Fidelity.
    pub fidelity: Option<f64>,
    /// The Free Transform tool's mode and whether its Constrain is on.
    pub transform: Option<(String, bool)>,
    /// The kind of dimension the Dimension tool draws.
    pub dimension: Option<String>,
    /// The document points the bar hangs under: the selected text geometry, selection or artboard corners, or
    /// the canvas's center on a blank canvas out of view.
    pub anchor: Arc<[Point]>,
    /// The live shape the Lock chip's properties popover shows.
    pub shape: Option<std::sync::Arc<vectorcraft_doc::Node>>,
}

/// Whether the objects `ids` (or anything inside them) are painted with a colour: a solid colour,
/// a gradient's stops or a mesh's points, which Recolor Artwork can change.
pub(crate) fn has_colors(doc: &vectorcraft_doc::Document, ids: &[vectorcraft_doc::NodeId]) -> bool {
    ids.iter().filter_map(|id| doc.node(*id)).any(vectorcraft_doc::swatches::node_has_colors)
}

/// The bounds of the artboards the Artboard tool has selected ([`crate::panels::artboards::picked`]).
fn picked_artboards_bounds(app: &VectorcraftApp) -> Option<Rect> {
    let st = app.session.active()?;
    let picked = crate::panels::artboards::picked(app, st.doc.artboards.len());
    picked.iter().filter_map(|i| st.doc.artboards.get(*i)).map(|a| a.rect).reduce(|a, b| a.union(b))
}

/// The Type tools whose Contextual Task Bar shows the text formatting controls. The Touch Type
/// tool has no bar: its own handles take the place of one.
pub(crate) const TYPE_TOOLS: [&str; 6] = ["type", "areaType", "typeOnPath", "verticalType", "verticalAreaType", "verticalTypeOnPath"];

/// Whether every selected object is a type object, with no anchors picked out.
fn only_type_selected(app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|st| {
        !st.selection.is_empty()
            && st.selection.anchors.is_empty()
            && st.selection.objects.iter().all(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))))
    })
}

/// Whether a selection tool is in use with something selected.
fn selection_tool_with_selection(app: &VectorcraftApp) -> bool {
    vectorcraft_tools::catalog::is_selection_tool(app.session.tool_id()) && app.session.active().is_some_and(|st| !st.selection.is_empty())
}

/// The basic shape tools whose Contextual Task Bar shows Edit Path, Fill, Stroke and the selected
/// shape's properties. The Line Segment tool is not one of them.
const SHAPE_TOOLS: [&str; 5] = ["rectangle", "roundedRectangle", "ellipse", "polygon", "star"];

/// Whether a basic shape tool is in use with one closed path selected whole, as each of those tools
/// leaves the shape it draws.
fn shape_tool_on_shape(app: &VectorcraftApp) -> bool {
    SHAPE_TOOLS.contains(&app.session.tool_id())
        && app.session.active().is_some_and(|st| {
            st.selection.objects.len() == 1
                && st.selection.anchors.is_empty()
                && st
                    .selection
                    .objects
                    .first()
                    .and_then(|id| st.doc.node(*id))
                    .is_some_and(|n| matches!(&n.kind, NodeKind::Path { path, .. } if path.is_closed()))
        })
}

/// Whether the Smooth tool is in use with a selected path it can smooth
/// ([`vectorcraft_tools::draw2::can_smooth`]). The answer is kept in `memo` for the document's
/// revision, which moves with every change of the document or the selection, so an unchanged
/// selection is not walked again each frame.
fn smooth_tool_on_paths(app: &VectorcraftApp, memo: &mut Memo) -> bool {
    if app.session.tool_id() != "smooth" {
        return false;
    }
    let Some(st) = app.session.active() else { return false };
    let key = (st.uid, st.revision);
    if let Some((k, found)) = *memo
        && k == key
    {
        return found;
    }
    let found = vectorcraft_tools::draw2::can_smooth(&st.doc, &st.selection);
    *memo = Some((key, found));
    found
}

/// The Free Transform, Dimension or Objects on Path tool in use with something selected, whose Contextual Task Bar shows
/// the tool's own options. The Dimension tool has no bar between its clicks, where one could cover the next point, and
/// the Objects on Path tool has one only for its groups, since with other art its next click is on a path nearby.
fn options_tool(app: &VectorcraftApp) -> Option<&'static str> {
    let selected = app.session.active().is_some_and(|st| !st.selection.is_empty());
    match app.session.tool_id() {
        "freeTransform" if selected => Some("freeTransform"),
        "dimension" if selected && !app.session.tool_busy() => Some("dimension"),
        "objectsOnPath" if crate::panels::properties::objects_on_path_detachable(app).is_some() => Some("objectsOnPath"),
        _ => None,
    }
}

/// The Contextual Task Bar's items with a tool of [`options_tool`]: Free Transform's Constrain and modes, the kind of
/// dimension with Tool Options…, or Objects on Path's Tool Options… with Detach and Expand for its groups.
fn options_tool_items(app: &VectorcraftApp, tool: &'static str, items: &mut Vec<Action>) {
    let tool_options = || (tl!("Tool Options…"), "settings", "tool.options", json!({ "tool": tool }));
    match tool {
        "freeTransform" => {
            items.push((tl!("Constrain"), "link", TASK_BAR_CONSTRAIN, json!({})));
            items.push((tl!("Transform Mode"), "dc-free-transform", TASK_BAR_TRANSFORM_MODE, json!({})));
        }
        "dimension" => {
            items.push((tl!("Dimension Type"), "", TASK_BAR_DIMENSION_TYPE, json!({})));
            items.push(tool_options());
        }
        _ => {
            items.push(tool_options());
            // Detach takes the object chosen with its Select/Move widget off the path, so it waits for one.
            if crate::panels::properties::objects_on_path_detachable(app) == Some(true) {
                items.push((tl!("Detach"), "dc-objects-on-path-detach", "object.objectsOnPath.detach", json!({})));
            }
            if crate::menus::enabled(app, "object.objectsOnPath.expand") {
                items.push((tl!("Expand"), "dc-objects-on-path-expand", "object.objectsOnPath.expand", json!({})));
            }
        }
    }
}

/// Whether the selection holds images together with other objects, for which the bar offers Make
/// Clipping Mask: at least one selected object is an image and at least one is not (a selected id
/// with no object counts as not an image). The walk stops once it has seen both. The answer is kept
/// in `memo` for the document's revision, as [`smooth_tool_on_paths`] keeps its own.
pub(crate) fn images_with_other_art(st: &vectorcraft_engine::DocState, memo: &mut Memo) -> bool {
    let key = (st.uid, st.revision);
    if let Some((k, found)) = *memo
        && k == key
    {
        return found;
    }
    let (mut image, mut other) = (false, false);
    let found = st.selection.objects.iter().any(|id| {
        if st.doc.node(*id).is_some_and(|o| matches!(o.kind, NodeKind::Image(_))) {
            image = true;
        } else {
            other = true;
        }
        image && other
    });
    *memo = Some((key, found));
    found
}

/// Whether the bar shows its blank canvas actions, Draw (Pencil) and Place Image: a selection tool is
/// in use and the active document has no artwork, only layers and guides.
fn blank_canvas(app: &VectorcraftApp) -> bool {
    fn no_art(nodes: &[std::sync::Arc<vectorcraft_doc::Node>]) -> bool {
        nodes.iter().all(|n| n.is_guide() || (n.is_layer() && n.children().is_none_or(|c| no_art(c))))
    }
    vectorcraft_tools::catalog::is_selection_tool(app.session.tool_id())
        && app.session.active().is_some_and(|st| st.selection.is_empty() && no_art(&st.doc.layers))
}

/// The four corners of `r`, in document points.
fn corners(r: Rect) -> [Point; 4] {
    [Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// The one-character byte range at the active caret edge, respecting UTF-8 boundaries.
fn caret_character(text: &str, start: usize, end: usize, caret: usize) -> Option<std::ops::Range<usize>> {
    if caret >= end {
        text.get(start..end)?.char_indices().next_back().map(|(offset, ch)| start + offset..start + offset + ch.len_utf8())
    } else {
        text.get(caret..end)?.char_indices().next().map(|(offset, ch)| caret + offset..caret + offset + ch.len_utf8())
    }
}

/// Whether the selected characters occupy more than one row. Text flowing around a wrap
/// obstacle can have several line fragments at the same baseline in one region.
fn selection_spans_text_lines(layout: &TextLayout, start: usize, end: usize) -> bool {
    if end <= start {
        return false;
    }
    let (Some(first), Some(last)) = (layout.lines.get(layout.line_of(start)), layout.lines.get(layout.line_of(end - 1))) else {
        return false;
    };
    (first.region, first.baseline) != (last.region, last.baseline)
}

/// Whether a forward caret sits after a hard or soft return on a different, present layout line.
fn forward_caret_after_return(layout: &vectorcraft_text::TextLayout, text: &str, start: usize, end: usize, caret: usize) -> bool {
    caret == end
        && end > start
        && text.get(..caret).is_some_and(|prefix| prefix.ends_with('\n') || prefix.ends_with('\u{2028}'))
        && layout.line_of(end - 1) != layout.line_of(end)
}

/// Points of complete selection quads or caret segments in page space. Like the Type tool's
/// highlight and caret, each piece is visible only if every point projects.
fn text_points_on_page<const N: usize>(
    pieces: impl IntoIterator<Item = [Point; N]>,
    xf: craft_geom::Affine,
    projection: Option<craft_geom::Homography>,
) -> Option<Vec<Point>> {
    let page = |point| {
        let point = xf * point;
        match projection {
            Some(projection) => projection.apply(point),
            None => Some(point),
        }
    };
    let points: Vec<_> = pieces
        .into_iter()
        .filter_map(|mut piece| {
            for point in &mut piece {
                *point = page(*point)?;
            }
            Some(piece)
        })
        .flatten()
        .collect();
    (!points.is_empty()).then_some(points)
}

/// Prefer the layout shared with the Type tool. Keep one fallback for later ranges in the same cache scope.
fn task_bar_text_layout(text: &TextObject, fallback: &mut Option<(TextObject, Arc<TextLayout>)>) -> Arc<TextLayout> {
    if let Some(layout) = vectorcraft_text::shared_layout(text) {
        return layout;
    }
    if let Some((cached, layout)) = fallback.as_ref()
        && cached == text
    {
        return layout.clone();
    }
    let layout = Arc::new(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text));
    *fallback = Some((text.clone(), layout.clone()));
    layout
}

fn text_selection_points(
    node: &vectorcraft_doc::Node,
    text: &TextObject,
    layout: &TextLayout,
    (start, end, caret): (usize, usize, usize),
) -> Option<Vec<Point>> {
    let projection = if matches!(text.kind, TextKind::Point) { node.projection() } else { None };
    if !matches!(text.kind, TextKind::OnPath { .. }) {
        let plain = text.plain_text();
        let caret_points = || {
            let (top, bottom) = vectorcraft_text::caret_position(layout, caret);
            text_points_on_page([[top, bottom]], text.xf, projection)
        };
        if forward_caret_after_return(layout, &plain, start, end, caret) {
            return caret_points();
        }
        if selection_spans_text_lines(layout, start, end)
            && let Some(active) = caret_character(&plain, start, end, caret)
        {
            let quads = vectorcraft_text::selection_quads(layout, active.start, active.end);
            // A backward selection can start at a return, which has a caret but no highlight.
            let points = if quads.is_empty() { caret_points() } else { text_points_on_page(quads, text.xf, projection) };
            if points.is_some() {
                return points;
            }
        }
    }
    text_points_on_page(vectorcraft_text::selection_quads(layout, start, end), text.xf, projection)
}

/// Whether the memoized text anchor can still be used: the setting is on and the Type tool still
/// edits characters of a text object. [`offered`] clears the cache when this stops holding, so a
/// route that never reaches [`selected_text_anchor`] (artboard or blank anchoring, no offer) does
/// not leave a stale layout behind.
fn text_anchor_applies(app: &VectorcraftApp) -> bool {
    app.session.prefs.task_bar_follows_text
        && crate::panels::character::text_editing_shown(app).is_some_and(|(id, start, end)| {
            start < end && app.session.active().is_some_and(|st| st.doc.node(id).is_some_and(|node| matches!(node.kind, NodeKind::Text(_))))
        })
}

/// The selected characters, or the active end of a multiline selection, while the Type tool edits it.
fn selected_text_anchor(app: &mut VectorcraftApp) -> Option<Arc<[Point]>> {
    if !app.session.prefs.task_bar_follows_text {
        app.canvas.task_bar_text_anchor = None;
        return None;
    }
    let Some((id, start, end)) = crate::panels::character::text_editing_shown(app) else {
        app.canvas.task_bar_text_anchor = None;
        return None;
    };
    if start >= end {
        app.canvas.task_bar_text_anchor = None;
        return None;
    }
    let caret = app
        .session
        .tool_options()
        .get("caret")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(end)
        .clamp(start, end);
    let Some(st) = app.session.active() else {
        app.canvas.task_bar_text_anchor = None;
        return None;
    };
    let Some(node) = st.doc.node(id) else {
        app.canvas.task_bar_text_anchor = None;
        return None;
    };
    let NodeKind::Text(text) = &node.kind else {
        app.canvas.task_bar_text_anchor = None;
        return None;
    };
    let key = (st.uid, st.revision, id, vectorcraft_text::layout_inputs());
    let slot = &mut app.canvas.task_bar_text_anchor;
    if slot.as_ref().is_some_and(|cache| cache.key != key || cache.snapshot.as_ptr() != Arc::as_ptr(&st.doc)) {
        *slot = None;
    }
    let cache = slot.get_or_insert_with(|| crate::caches::TaskBarTextAnchorCache {
        key,
        snapshot: Arc::downgrade(&st.doc),
        points: None,
        fallback_layout: None,
    });
    let range = (start, end, caret);
    if let Some((cached, points)) = &cache.points
        && *cached == range
    {
        return points.clone();
    }
    let layout = task_bar_text_layout(text, &mut cache.fallback_layout);
    let points = text_selection_points(node, text, &layout, range).map(Arc::from);
    cache.points = Some((range, points.clone()));
    points
}

/// The document points the bar hangs under (the framework hangs it under the lowest of their corners on screen,
/// centred on them, so a rotated view keeps it below): the selected artboards or the selection; on a blank canvas,
/// which has no selection, the active artboard when part of it is in view, else the canvas's center. Empty with
/// nothing to sit under.
fn anchor(app: &mut VectorcraftApp, view: &CanvasView, on_artboards: bool, blank: bool) -> Arc<[Point]> {
    if blank {
        let board = app.session.active().and_then(|st| {
            let last = st.doc.artboards.len().checked_sub(1)?;
            st.doc.artboards.get(app.view().map_or(0, |v| v.artboard).min(last)).map(|a| a.rect)
        });
        let shown = board.filter(|b| egui::Rect::from_points(&view.quad(*b)).intersects(view.rect));
        return shown.map_or_else(|| Arc::from([view.to_doc(view.rect.center())]), |r| Arc::from(corners(r)));
    }
    if !on_artboards && let Some(points) = selected_text_anchor(app) {
        return points;
    }
    let bounds = if on_artboards { picked_artboards_bounds(app) } else { app.selection_bounds() };
    bounds.map(corners).map(Arc::from).unwrap_or_default()
}

/// Whether a Type tool edits type, or has type selected: its bar then shows only the text
/// formatting controls.
fn type_tool_on_type(app: &VectorcraftApp) -> bool {
    TYPE_TOOLS.contains(&app.session.tool_id()) && (crate::panels::character::text_editing(app).is_some() || only_type_selected(app))
}

/// Whether the Contextual Task Bar shows the font family, font style and Font Size controls: a
/// Type tool edits or has selected type, or a selection tool has only type selected.
fn task_bar_shows_type(app: &VectorcraftApp) -> bool {
    type_tool_on_type(app) || (selection_tool_with_selection(app) && only_type_selected(app))
}

/// What the Contextual Task Bar offers for the tool and selection in use, without the place it hangs at. The
/// per-tool rules:
/// With the Artboard tool it offers Resize (Artboard Options), Duplicate, Rearrange (the selected artboards)
/// and Export (Export for Screens).
/// A basic shape selected with the Selection tool shows a Shape Properties button in place of Lock.
/// While a basic shape tool (Rectangle, Rounded Rectangle, Ellipse, Polygon or Star) has one closed
/// path selected, as after it draws one, the bar offers Edit Path, Fill and Stroke, and Shape
/// Properties for a live rectangle, rounded rectangle, ellipse, polygon or star; with nothing selected, or
/// any other selection, those tools show no bar. While the Smooth tool has a path it can smooth
/// selected, the bar shows the tool's Fidelity field and Tool Options…; with no such path it shows
/// no bar. With something selected, the Free Transform tool's bar shows Constrain and the tool's modes, the
/// Dimension tool's the kind of dimension and Tool Options…, and the Objects on Path tool's Tool Options… with
/// Detach and Expand for its groups ([`options_tool`]). Selected type also shows the font family, font style
/// and Font Size controls before its Fill.
/// While a Type tool edits type, or has type selected, the bar shows only those controls and the Fill.
/// On a blank canvas, a document with no artwork and a selection tool in use, it offers Draw (Pencil)
/// and Place Image. More › Bar Actions turns each action and chip off; the bar leaves out the ones
/// that are off. `None` where the bar is not shown.
fn offer(app: &VectorcraftApp, images_memo: &mut Memo, smooth_memo: &mut Memo) -> Option<Offer> {
    let on_artboards = app.session.tool_id() == "artboard";
    // Text added with a Type tool shows its formatting controls, as the help page describes
    // (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/contextual-task-bar-overview.html>).
    let typing = type_tool_on_type(app);
    // A blank canvas offers Draw (Pencil) and Place Image, as the same help page describes.
    let blank = !on_artboards && blank_canvas(app);
    // A basic shape tool with its shape selected offers Edit Path, Fill, Stroke and the shape's
    // properties, as the same help page describes.
    let shaping = shape_tool_on_shape(app);
    // The Smooth tool with a path to smooth offers its option, Fidelity, as the same help page
    // describes for the Smooth tool, and Tool Options… for its dialog.
    let smoothing = smooth_tool_on_paths(app, smooth_memo);
    // The Free Transform, Dimension and Objects on Path tools offer their options too, as the same help page describes.
    let options_tool = options_tool(app);
    if !(on_artboards || typing || blank || shaping || smoothing || options_tool.is_some() || selection_tool_with_selection(app)) {
        return None;
    }
    // Selected type has the font controls too, as the help page describes
    // (<https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/font-options-overview.html>).
    let fonts = task_bar_shows_type(app);
    let st = app.session.active()?;
    let n = st.selection.len();
    let first = st.selection.objects.first().and_then(|id| st.doc.node(*id));
    let is_group = first.as_ref().is_some_and(|f| matches!(f.kind, NodeKind::Group { .. }));
    let is_image = first.as_ref().is_some_and(|f| matches!(f.kind, NodeKind::Image(_)));
    let linked_image = first.as_ref().is_some_and(|f| matches!(&f.kind, NodeKind::Image(im) if im.link.is_some()));
    let is_placed = first.as_ref().is_some_and(|f| matches!(f.kind, NodeKind::PlacedDocument(_)));
    let is_clip_group = first.as_ref().is_some_and(|f| matches!(f.kind, NodeKind::Group { clip: true, .. }));
    let is_compound = first.as_ref().is_some_and(|f| matches!(f.kind, NodeKind::Compound { .. }));
    let open_path = first.as_ref().is_some_and(|f| matches!(&f.kind, NodeKind::Path { path, .. } if !path.is_closed()));
    let text = first.as_ref().and_then(|f| match &f.kind {
        NodeKind::Text(t) => Some(&t.kind),
        _ => None,
    });
    // Images and vector art selected together: a clipping mask is the likely next step.
    let mixed = n > 1 && images_with_other_art(st, images_memo);
    // An Image Trace object: the group the engine names "Image Trace", its source image first.
    let is_trace = is_group
        && first.as_ref().is_some_and(|f| {
            f.name.as_deref() == Some("Image Trace") && f.children().is_some_and(|c| c.first().is_some_and(|i| matches!(i.kind, NodeKind::Image(_))))
        });
    // A basic shape (a live rectangle, rounded rectangle, ellipse, polygon or star) selected whole with the
    // Selection tool or a basic shape tool: its properties take the place of Lock, as the help page
    // describes (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/contextual-task-bar-overview.html>).
    use vectorcraft_doc::LiveShape;
    let shape = first
        .filter(|f| {
            n == 1
                && st.selection.anchors.is_empty()
                && (app.session.tool_id() == "selection" || shaping)
                && matches!(&f.kind, NodeKind::Path { live: Some(l), .. }
                    if matches!(**l, LiveShape::Rectangle { .. } | LiveShape::Ellipse { .. } | LiveShape::Polygon { .. } | LiveShape::Star { .. }))
        })
        .cloned()
        .map(std::sync::Arc::new);
    let mut items: Vec<Action> = vec![];
    let none = || json!({});
    // Edit Path: the Direct Selection tool, to edit the path's anchors.
    let edit_path = || (tl!("Edit Path"), "dc-direct", "tool.select", json!({"tool": "directSelection"}));
    if on_artboards {
        artboard_items(&mut items);
    } else if blank {
        // Draw (Pencil) switches to the Pencil tool; Place Image picks files for the Place dialog.
        items.push((tl!("Draw (Pencil)"), "pencil", "tool.select", json!({"tool": "pencil"})));
        items.push((tl!("Place Image"), "image", "file.place", none()));
    } else if shaping {
        // A basic shape tool's one action; its Fill, Stroke and Shape Properties follow as chips.
        items.push(edit_path());
    } else if smoothing {
        // The Fidelity field, then Tool Options… for the dialog that shows it with its slider.
        items.push((tl!("Fidelity:"), "", TASK_BAR_FIDELITY, none()));
        items.push((tl!("Tool Options…"), "settings", "tool.options", json!({"tool": "smooth"})));
    } else if let Some(tool) = options_tool {
        options_tool_items(app, tool, &mut items);
    } else if !typing {
        // The selection tools' object actions. A Type tool's bar leaves them out, Create Outlines
        // and the type conversions included.
        // As in the reference app, an image offers Image Trace, Crop Image and Remove Background, and
        // traced art offers Expand (<https://community.adobe.com/announcements-651/contextual-task-bar-in-illustrator-2025-quick-actions-when-you-need-them-1546580>,
        // <https://community.adobe.com/announcements-651/ai-powered-image-editing-features-in-illustrator-1624061>).
        if n == 1 && is_image {
            items.push((tl!("Image Trace"), "image", TASK_BAR_IMAGE_TRACE, none()));
            items.push((tl!("Crop Image"), "dc-pf-crop", "ui.cropImage", none()));
            if crate::menus::enabled(app, crate::addons::image::REMOVE_BACKGROUND) {
                items.push((tl!("Remove Background"), "eraser", crate::addons::image::REMOVE_BACKGROUND, none()));
            }
            items.push((tl!("Concept to Vector"), "sparkles", crate::panels::concept_vector::OPEN, none()));
            // A linked image also offers Embed, Relink and Edit Original, and an embedded image Relink, as the help
            // page describes (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/contextual-task-bar-overview.html>).
            link_items(app, st.selection.objects[0].0, linked_image, &mut items);
        }
        // Direct-selected anchors take the place of a path's Offset Path and Simplify. For them the bar
        // offers Remove, Connect, Cut and Convert to corner or smooth, as the reference app does
        // (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/contextual-task-bar-overview.html>).
        // These run the same commands as the Control bar's anchor buttons.
        let anchors = !st.selection.anchors.is_empty();
        // With the Direct Selection tool, a path selected whole offers its anchor points' actions
        // too, as the reference app's bar does for any path that tool selects (same page), and Edit
        // Path, which only switches to that tool, is left out (#4469).
        // The Shared Points tool, which edits anchors as Direct Selection does, offers the same.
        let direct = matches!(app.session.tool_id(), "directSelection" | vectorcraft_tools::shared::ID);
        if anchors {
            items.push((tl!("Remove Anchor Points"), "dc-pen-delete", "path.removeAnchors", none()));
            items.push((tl!("Connect"), "dc-join", "path.join", none()));
            items.push((tl!("Cut Path"), "scissors", "path.cutAtAnchors", none()));
            items.push((tl!("Convert Selected Anchor Points to Corner"), "dc-anchor", TASK_BAR_TO_CORNER, none()));
            items.push((tl!("Convert Selected Anchor Points to Smooth"), "dc-anchor-smooth", TASK_BAR_TO_SMOOTH, none()));
        }
        // As in the reference app, open paths offer Join and Edit Path, compound paths and clipping
        // masks their Release, images selected with vector art Make Clipping Mask, type converts
        // between point and area type, and type on a path offers its options (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/contextual-task-bar-overview.html>).
        if n > 1 {
            items.push((tl!("Group"), "dc-group", "object.group", none()));
            if mixed {
                items.push((tl!("Make Clipping Mask"), "dc-pf-crop", "object.clippingMask.make", none()));
            } else {
                items.push((tl!("Unite"), "dc-pf-unite", TASK_BAR_UNITE, none()));
            }
        } else if is_trace {
            items.push((tl!("Expand"), "dc-image-trace-expand", "imageTrace.expand", none()));
            items.push((tl!("Concept to Vector"), "sparkles", crate::panels::concept_vector::OPEN, none()));
        } else if is_clip_group {
            items.push((tl!("Edit Clipping Path"), "dc-direct", "object.clippingMask.editMask", none()));
            items.push((tl!("Release Clipping Mask"), "dc-clipping-mask-release", "object.clippingMask.release", none()));
        } else if is_group {
            items.push((tl!("Ungroup"), "dc-ungroup", "object.ungroup", none()));
            // Isolate is left out while Enter Isolation Mode is off, as it is while an opacity mask is edited.
            if crate::menus::enabled(app, "object.isolate") {
                items.push((tl!("Isolate"), "dc-isolate", "object.isolate", none()));
            }
        } else if is_compound {
            if !direct {
                items.push(edit_path());
            }
            items.push((tl!("Release Compound Path"), "dc-compound-path-release", "object.compoundPath.release", none()));
        } else if let Some(kind) = text {
            items.push((tl!("Create Outlines"), "type", "type.createOutlines", none()));
            // Point type converts to area type and back. The overview above gives type on a path an item to add
            // an effect and rearrange the text; here it opens Type on a Path Options.
            match kind {
                TextKind::Area { .. } => items.push((tl!("Convert To Point Type"), "type", "type.convertToPointType", none())),
                TextKind::Point => items.push((tl!("Convert To Area Type"), "dc-type-area", "type.convertToAreaType", none())),
                TextKind::OnPath { .. } => {
                    items.push((tl!("Type on a Path Options"), "dc-type-path", "type.pathOptions", none()));
                    center_on_path_items(app, &mut items);
                }
            }
            // Dynamic Text turns on or off for type on a path and area type (Block), and turns point type into area
            // type with Block on, as the Type menu's item does; left out for type in a thread
            // (<https://helpx.adobe.com/photoshop/desktop/text-typography/work-with-dynamic-text/adjust-formatting-and-resize-text-with-dynamic-text.html>).
            if crate::menus::enabled(app, "type.dynamicText") {
                items.push((tl!("Dynamic Text"), "dc-dynamic-text", "type.dynamicText", none()));
            }
        } else if is_image {
            // Offset Path and Simplify don't apply to an image.
        } else if is_placed {
            // A placed document is always linked: it offers Embed, Relink and Edit Original, as a linked image does,
            // and none of a path's actions.
            link_items(app, st.selection.objects[0].0, true, &mut items);
        } else if !anchors && direct {
            // The two convert buttons convert every anchor of a path selected whole; Remove and Cut
            // need anchors picked out, so they wait for them. Simplify and Smooth open their
            // sliders, as Object › Path › Simplify… and Smooth… do; the page above names Smooth as
            // adjusting the path's curvature, apart from converting its anchor points.
            if open_path {
                items.push((tl!("Connect"), "dc-join", "path.join", none()));
            }
            items.push((tl!("Convert Selected Anchor Points to Corner"), "dc-anchor", TASK_BAR_TO_CORNER, none()));
            items.push((tl!("Convert Selected Anchor Points to Smooth"), "dc-anchor-smooth", TASK_BAR_TO_SMOOTH, none()));
            items.push((tl!("Simplify"), "spline", "object.path.simplify", none()));
            items.push((tl!("Smooth"), "dc-smooth", "object.path.smooth", none()));
        } else if !anchors {
            if open_path {
                items.push((tl!("Join"), "dc-join", "path.join", none()));
            }
            items.push(edit_path());
            items.push((tl!("Offset Path"), "dc-offset-path", "object.path.offsetPath", none()));
            items.push((tl!("Simplify"), "spline", "object.path.simplify", none()));
        }
        items.push((tl!("Duplicate"), "copy", "edit.duplicate", none()));
    }
    let colored = has_colors(&st.doc, &st.selection.objects);
    // The selected objects' Fill, Stroke, Recolor Artwork (when they have colours to recolour) and
    // Lock (a basic shape's properties instead), left out with the Artboard tool and on a blank
    // canvas, which have no selected objects. A Type tool's bar has the Fill alone. A basic shape
    // tool's bar has the Fill, the Stroke and a live shape's Shape Properties. The bars of the Smooth,
    // Free Transform, Dimension and Objects on Path tools have none of them.
    let objects = !on_artboards && !blank && !smoothing && options_tool.is_none();
    let chips: Vec<Chip> = [
        (objects, Chip::Fill),
        (objects && !typing, Chip::Stroke),
        (objects && !typing && !shaping && colored, Chip::Recolor),
        (objects && !typing && (!shaping || shape.is_some()), Chip::Lock),
    ]
    .into_iter()
    .filter_map(|(shown, chip)| shown.then_some(chip))
    .collect();
    let hidden = &app.ui.task_bar_hidden_actions;
    let is_shown = |id: Option<&str>| id.is_none_or(|a| !hidden.contains(a));
    let mut listed: Vec<(&'static str, Option<&'static str>, bool)> = items
        .iter()
        .map(|(label, _, cmd, params)| {
            let id = action_id(cmd, params);
            (*label, id, is_shown(id))
        })
        .collect();
    items.retain(|(_, _, cmd, params)| is_shown(action_id(cmd, params)));
    listed.extend(chips.iter().map(|c| {
        let id = c.id(shape.is_some());
        (c.label(shape.is_some()), Some(id), is_shown(Some(id)))
    }));
    let chips = chips.into_iter().filter(|c| is_shown(Some(c.id(shape.is_some())))).collect();
    let fidelity = if smoothing { app.session.tool_options()["fidelity"].as_f64() } else { None };
    let transform = options_tool.and_then(|_| crate::free_transform::options(app));
    let dimension = (options_tool == Some("dimension")).then(|| app.session.tool_options()["mode"].as_str().unwrap_or("linear").to_owned());
    Some(Offer { actions: items, listed, chips, fonts, fidelity, transform, dimension, anchor: Arc::default(), shape })
}

/// What the bar offers and where it hangs, for this canvas view; `None` where it shows no bar.
pub(crate) fn offered(app: &mut VectorcraftApp) -> Option<Offer> {
    if !text_anchor_applies(app) {
        app.canvas.task_bar_text_anchor = None;
    }
    let view = app.canvas_view()?;
    let (mut images, mut smooth) = (app.canvas.images_with_other_art, app.canvas.smooth_paths);
    let offer = offer(app, &mut images, &mut smooth);
    app.canvas.images_with_other_art = images;
    app.canvas.smooth_paths = smooth;
    let mut offer = offer?;
    let on_artboards = app.session.tool_id() == "artboard";
    let blank = !on_artboards && blank_canvas(app);
    let uid = app.session.active()?.uid;
    // A live font preview restyles the selected text, so its bounds follow the hovered family and would drag the bar,
    // and the font list open from it, along. The bar stays where it hung before the preview began.
    let held = app.font_preview_owner.and_then(|_| app.canvas.task_bar_anchor.take()).filter(|(held_uid, _)| *held_uid == uid);
    offer.anchor = match held {
        Some((_, points)) => points,
        None => anchor(app, &view, on_artboards, blank),
    };
    app.canvas.task_bar_anchor = (!offer.anchor.is_empty()).then(|| (uid, offer.anchor.clone()));
    (!offer.anchor.is_empty()).then_some(offer)
}

/// Publishes the states of More › Bar Actions' rows: each action and chip the bar offers is named and checked while
/// it shows, and Reset Bar Actions is enabled while any is off. The commands are the ones `window.taskBar.actions`
/// and `window.taskBar.resetActions` run.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let (mut images, mut smooth) = (app.canvas.images_with_other_art, app.canvas.smooth_paths);
    for (label, id, shown) in offer(app, &mut images, &mut smooth).into_iter().flat_map(|o| o.listed) {
        if let Some(id) = id {
            let command = CommandRef::with_params("window.taskBar.actions", json!({ "action": id }));
            states.set(command, CommandState::new().title(bar_action_name(label)).checked(shown));
        }
    }
    states.set(CommandRef::new("window.taskBar.resetActions"), CommandState::new().enabled(!app.ui.task_bar_hidden_actions.is_empty()));
}

/// The rows More Options shows after the framework's own: Bar Actions, Reset Bar Actions and Show Properties Panel.
fn more_rows(offer: &Offer) -> Vec<PanelRow> {
    let actions = offer
        .listed
        .iter()
        .filter_map(|(_, id, _)| *id)
        .map(|id| PanelRow::Command(CommandRef::with_params("window.taskBar.actions", json!({ "action": id }))))
        .collect();
    vec![
        PanelRow::Submenu(Label::from(tl!("Bar Actions")), actions),
        PanelRow::Command(CommandRef::new("window.taskBar.resetActions")),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::with_params("window.panel", json!({"panel": "properties"}))),
    ]
}

/// VectorCraft's words for a canvas bar's More Options button, its grip (`grip`) and the rows the framework puts in
/// More Options (`hide`, and the commands `pin` and `reset`, named by their titles), over the framework's words. Outside
/// English, a word the language's catalog does not translate keeps the framework's translation.
pub(crate) fn bar_words(lang: crate::i18n::Lang, grip: &'static str, hide: &'static str, pin: &str, reset: &str) -> WordRows {
    fn plain(lang: crate::i18n::Lang, english: &'static str) -> (&'static str, &'static str) {
        (english, crate::i18n::tr(lang, english))
    }
    fn command(lang: crate::i18n::Lang, id: &str) -> (&'static str, &'static str) {
        let english = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == id).map_or("", |c| c.1);
        (english, crate::i18n::tr_id(lang, id, english))
    }
    let words = [
        ("taskBar.more", plain(lang, "More Options")),
        ("taskBar.move", plain(lang, grip)),
        ("taskBar.hide", plain(lang, hide)),
        ("taskBar.pin", command(lang, pin)),
        ("taskBar.reset", command(lang, reset)),
    ];
    words
        .into_iter()
        .filter(|(_, (english, shown))| !english.is_empty() && (lang == crate::i18n::Lang::EN || shown != english))
        .filter_map(|(id, (_, shown))| Some((CanvasControlWords::word(id)?, shown)))
        .fold(WordRows::new(), |rows, (word, shown)| rows.row(word, shown))
}

/// The layer a press in this pass hit, found before the bar shows: a bar that returns covers its new place at once.
pub(crate) fn pressed_layer(ctx: &egui::Context) -> Option<egui::LayerId> {
    let at = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten())?;
    ctx.layer_id_at(at)
}

/// Places the bar's layer among the other layers of its order, in each pass that shows it. A bar whose canvas is drawn in
/// one of them, the `host` (a floating document window), stays right above it, and a press on the bar brings both to the
/// front. Any other bar goes below all of them in the pass it `appeared` in, for the first time or again. The other layers
/// keep the order that presses and the app's own raises give them in this pass. The window in `pressed`
/// ([`pressed_layer`]) goes to the front although the bar that appeared covers the press.
pub(crate) fn place_among_windows(ctx: &egui::Context, bar: egui::LayerId, host: egui::LayerId, appeared: bool, pressed: Option<egui::LayerId>) {
    if appeared
        && let Some(window) = pressed.filter(|&layer| layer.order == bar.order && layer != bar)
        && pressed_layer(ctx) == Some(bar)
    {
        ctx.move_to_top(window);
    }
    // egui puts the sublayers set in a pass right above their parent once it has sorted that pass's raises. Raising the
    // windows here instead would undo the raise of a single one, and would show one that closes in this pass again.
    if host.order == bar.order {
        if pressed == Some(bar) {
            ctx.move_to_top(host);
        }
        ctx.set_sublayer(host, bar);
        return;
    }
    if !appeared {
        return;
    }
    let windows: Vec<_> =
        ctx.memory(|m| m.layer_ids().filter(|&layer| layer != bar && layer.order == bar.order && m.areas().parent_layer(layer).is_none()).collect());
    for window in windows {
        ctx.set_sublayer(bar, window);
    }
}

/// The Contextual Task Bar: a floating pill under the selection with the most likely next actions
/// ([`offered`]). Its grip drags it anywhere on the canvas; unpinned it keeps that offset as it follows the
/// selection, pinned it stays put ([`super::bar_place::KeyedPlace`]). More Options › Bar Actions turns each action
/// and chip the bar offers on or off ([`TASK_BAR_ACTIONS`], [`TASK_BAR_CHIPS`]); with every one of them off, the
/// bar still shows its grip and More Options, where they turn back on. Returns the bar's rect on screen, or `None`
/// when the canvas has no room for the bar.
pub(super) fn task_bar(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, appeared: bool) -> Option<egui::Rect> {
    let words = bar_words(app.ui_language(), "Move Bar", "Hide Bar", "window.taskBar.pin", "window.taskBar.reset");
    with_env(ui, |env| env.words = Some(WordsOverride::Overlay(words)), |ui| shown_task_bar(app, ui, space, appeared))
}

/// The Contextual Task Bar of [`task_bar`], in a scope with the bar's words.
fn shown_task_bar(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, appeared: bool) -> Option<egui::Rect> {
    let offer = offered(app)?;
    let key = (app.session.active()?.uid, false);
    let mut local = app.ui.task_bar_place.for_key(key);
    let before = local;
    let paints = chip_paints(app, ui.ctx());
    let paint_popover = app.session.prefs.task_bar_paint_popover;
    crate::panels::retain_task_bar_paint_popover(
        app,
        ui,
        paint_popover && offer.chips.contains(&Chip::Fill),
        paint_popover && offer.chips.contains(&Chip::Stroke),
    );
    // What the members show, read once for the runs of the bar's body in this pass.
    let members = members::Shown::of(app, ui.ctx(), &offer, paints);
    let mut picked: Vec<Picked> = Vec::new();
    let area = super::bar_area(app, ui, space.view.rect);
    // The layer the bar is drawn in. A bar without room for its rows only runs its body to measure it.
    let mut layer = None;
    let pressed = pressed_layer(ui.ctx());
    let shown = TaskBar::new(tl!("Contextual Task Bar"), &offer.anchor, Bind::bound(&mut local))
        .grip(TaskBarGrip::Bar)
        .member_gap(Gap::Item)
        .hang_gap(TaskBarHang::ClearOfHandles)
        .edge(BarEdge::Accent)
        .more_rows(more_rows(&offer))
        .show(ui, area, |ui, _| {
            if !craft::ui::runtime::measure::active(ui.ctx()) {
                layer = Some(ui.layer_id());
            }
            members::show(app, ui, &offer, &members, &mut picked);
        });
    // A bar that lost its room still runs its body while it fades out, at the size it had. The half point allows for the
    // rounding of the bar's own rect.
    let rect = shown.output.rect;
    let layer = layer.filter(|_| area.is_positive() && rect.height() <= area.height() + 0.5);
    if let Some(layer) = layer {
        place_among_windows(ui.ctx(), layer, ui.layer_id(), appeared, pressed);
    }
    let mut run: Option<(&'static str, serde_json::Value)> = None;
    // Whether Alt was held for the click that set `run`.
    let mut alt = false;
    let mut show_swatches = false;
    for pick in picked {
        match pick {
            Picked::Run(cmd, params, held) => (run, alt) = (Some((cmd, params)), held),
            Picked::Swatches => show_swatches = true,
        }
    }
    let hide = shown.output.hide;
    if local != before {
        app.ui.task_bar_place.set(key, local);
    }
    if hide {
        run = Some(("window.taskBar", json!({})));
    }
    // The Swatches panel shows where it is docked, floating or closed. A panel in an icon column
    // toggles when activated, so an open flyout stays as it is.
    if show_swatches
        && app.ui.open_panel.as_deref() != Some("swatches")
        && let Err(e) = app.run("window.panel.activate", json!({ "panel": "swatches" }))
    {
        app.status(e);
    }
    match run {
        // Embed embeds the selected linked image or placed document, as Properties' Embed does.
        Some((TASK_BAR_EMBED, p)) => crate::panels::links::embed_images(app, p["id"].as_u64().into_iter().collect()),
        // Image Trace traces the image at once with the Default preset. As a quick trace from
        // Properties or the Control bar, it leaves the Image Trace panel as it was.
        Some((TASK_BAR_IMAGE_TRACE, _)) => crate::menus::invoke(app, "imageTrace.make", json!({"preset": "Default"})),
        // The Artboard tool's buttons: Artboard Options for the active artboard, as Properties'
        // icon opens it; Duplicate and Rearrange for every selected artboard.
        Some((TASK_BAR_ARTBOARD_OPTIONS, _)) => crate::menus::invoke(app, "tool.options", json!({"tool": "artboard"})),
        Some((TASK_BAR_DUPLICATE_ARTBOARDS, _)) => crate::panels::artboards::duplicate_picked(app),
        Some((TASK_BAR_REARRANGE_ARTBOARDS, _)) => crate::panels::artboards::open_rearrange_selected(app),
        // The convert buttons convert the direct-selected anchors, as the Control bar's buttons do.
        Some((TASK_BAR_TO_CORNER, _)) => crate::menus::invoke(app, "path.convertAnchors", json!({"to": "corner"})),
        Some((TASK_BAR_TO_SMOOTH, _)) => crate::menus::invoke(app, "path.convertAnchors", json!({"to": "smooth"})),
        // Unite is the Pathfinder panel's Shape Mode: Alt, read from the click, and the Compound
        // Shapes setting make a compound shape, and selected members take the mode (#6333).
        Some((TASK_BAR_UNITE, _)) => {
            let members = !vectorcraft_engine::cmd::selected_member_modes(&app.session).is_empty();
            crate::panels::pathfinder::shape_mode(app, "unite", vectorcraft_doc::ShapeMode::Add, members, alt);
        }
        Some((c, p)) => crate::menus::invoke(app, c, p),
        None => {}
    }
    layer.map(|_| rect)
}

/// The controls the Contextual Task Bar shows after its actions: the Fill and Stroke chips,
/// Recolor Artwork, and Lock or a basic shape's Shape Properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chip {
    Fill,
    Stroke,
    Recolor,
    Lock,
}

impl Chip {
    /// The chip's id in [`TASK_BAR_CHIPS`]; Lock is `shapeProperties` while it shows a basic
    /// `shape`'s properties.
    pub(crate) fn id(self, shape: bool) -> &'static str {
        match self {
            Chip::Fill => "fill",
            Chip::Stroke => "stroke",
            Chip::Recolor => "recolor",
            Chip::Lock if shape => "shapeProperties",
            Chip::Lock => "lock",
        }
    }

    /// The chip's name in More Options › Bar Actions, translated.
    fn label(self, shape: bool) -> &'static str {
        match self {
            Chip::Fill => tl!("Fill"),
            Chip::Stroke => tl!("Stroke"),
            Chip::Recolor => tl!("Recolor Artwork"),
            Chip::Lock if shape => tl!("Shape Properties"),
            Chip::Lock => tl!("Lock"),
        }
    }
}

/// The Contextual Task Bar's actions that More Options › Bar Actions turns on or off
/// (`window.taskBar.actions {action, visible?}`): each action's id, the command its button runs and
/// the `tool` that command names, if any. An action that is off stays out of the bar, and More
/// Options does not list it either; turning one off changes only the bar. Every action starts on.
pub(crate) const TASK_BAR_ACTIONS: [(&str, &str, Option<&str>); 48] = [
    ("imageTrace", TASK_BAR_IMAGE_TRACE, None),
    ("cropImage", "ui.cropImage", None),
    ("removeBackground", crate::addons::image::REMOVE_BACKGROUND, None),
    ("conceptToVector", crate::panels::concept_vector::OPEN, None),
    ("embed", TASK_BAR_EMBED, None),
    ("relink", TASK_BAR_RELINK, None),
    ("editOriginal", "links.editOriginal", None),
    ("removeAnchorPoints", "path.removeAnchors", None),
    ("join", "path.join", None),
    ("cutPath", "path.cutAtAnchors", None),
    ("convertToCorner", TASK_BAR_TO_CORNER, None),
    ("convertToSmooth", TASK_BAR_TO_SMOOTH, None),
    ("group", "object.group", None),
    ("makeClippingMask", "object.clippingMask.make", None),
    ("unite", TASK_BAR_UNITE, None),
    ("expand", "imageTrace.expand", None),
    ("editClippingPath", "object.clippingMask.editMask", None),
    ("releaseClippingMask", "object.clippingMask.release", None),
    ("ungroup", "object.ungroup", None),
    ("isolate", "object.isolate", None),
    ("editPath", "tool.select", Some("directSelection")),
    ("releaseCompoundPath", "object.compoundPath.release", None),
    ("createOutlines", "type.createOutlines", None),
    ("convertToPointType", "type.convertToPointType", None),
    ("convertToAreaType", "type.convertToAreaType", None),
    ("typeOnPathOptions", "type.pathOptions", None),
    ("centerOnTop", "type.pathCenter.top", None),
    ("centerOnBottom", "type.pathCenter.bottom", None),
    ("dynamicText", "type.dynamicText", None),
    ("offsetPath", "object.path.offsetPath", None),
    ("simplify", "object.path.simplify", None),
    ("smooth", "object.path.smooth", None),
    ("duplicate", "edit.duplicate", None),
    ("drawPencil", "tool.select", Some("pencil")),
    ("placeImage", "file.place", None),
    ("fidelity", TASK_BAR_FIDELITY, None),
    ("smoothToolOptions", "tool.options", Some("smooth")),
    ("constrain", TASK_BAR_CONSTRAIN, None),
    ("transformMode", TASK_BAR_TRANSFORM_MODE, None),
    ("dimensionType", TASK_BAR_DIMENSION_TYPE, None),
    ("dimensionToolOptions", "tool.options", Some("dimension")),
    ("objectsOnPathToolOptions", "tool.options", Some("objectsOnPath")),
    ("detachFromPath", "object.objectsOnPath.detach", None),
    ("expandObjectsOnPath", "object.objectsOnPath.expand", None),
    ("resizeArtboard", TASK_BAR_ARTBOARD_OPTIONS, None),
    ("duplicateArtboards", TASK_BAR_DUPLICATE_ARTBOARDS, None),
    ("rearrangeArtboards", TASK_BAR_REARRANGE_ARTBOARDS, None),
    ("exportArtboards", "file.exportForScreens", None),
];

/// The ids of the Contextual Task Bar's chips that More Options › Bar Actions turns on or off,
/// as [`TASK_BAR_ACTIONS`] are.
pub(crate) const TASK_BAR_CHIPS: [&str; 5] = ["fill", "stroke", "recolor", "lock", "shapeProperties"];

/// Whether `id` names one of the Contextual Task Bar's actions or chips.
pub(crate) fn is_task_bar_action(id: &str) -> bool {
    TASK_BAR_ACTIONS.iter().any(|a| a.0 == id) || TASK_BAR_CHIPS.contains(&id)
}

/// The id in [`TASK_BAR_ACTIONS`] of the bar's item that runs `cmd` with `params`.
fn action_id(cmd: &str, params: &serde_json::Value) -> Option<&'static str> {
    let tool = params.get("tool").and_then(serde_json::Value::as_str);
    TASK_BAR_ACTIONS.iter().find(|(_, c, t)| *c == cmd && *t == tool).map(|a| a.0)
}

/// The name More Options › Bar Actions lists for the bar's item `label`: without a field's colon
/// (a full-width one too), the space some languages put before it, or a final ellipsis (`…` or
/// `...`), in whichever order they come.
pub(crate) fn bar_action_name(label: &str) -> &str {
    let mut name = label.trim_end();
    loop {
        let rest = name.trim_end_matches([':', '：', '…']);
        let rest = rest.strip_suffix("...").unwrap_or(rest).trim_end();
        if rest == name {
            return name;
        }
        name = rest;
    }
}

/// Reads the Contextual Task Bar's actions and chips that are off, as kept in the preferences. Ids
/// the bar does not have are dropped, and a value that is not a list of strings reads as none off,
/// so the bar shows every action.
pub(crate) fn read_hidden_task_bar_actions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<std::collections::BTreeSet<String>, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    let ids = value.as_array().into_iter().flatten().filter_map(serde_json::Value::as_str);
    Ok(ids.filter(|id| is_task_bar_action(id)).map(str::to_string).collect())
}

/// The paints the Fill and Stroke chips show, and whether each is mixed ("?"): the proxies', or
/// while a Type tool edits type, the edited characters' fill, which a swatch picked then paints.
pub(crate) fn chip_paints(app: &VectorcraftApp, ctx: &egui::Context) -> (vectorcraft_color::Paint, vectorcraft_color::Paint, bool, bool) {
    let (fill, stroke) = crate::panels::current_paints(app);
    let (fill_mixed, stroke_mixed) = crate::panels::mixed_paints(app, ctx);
    if crate::panels::character::text_editing(app).is_some()
        && let Some((chars, _)) = crate::panels::character::text_style(app)
    {
        let mixed = crate::panels::character::shared(app, |s| s.fill.clone()).is_none();
        return (chars.fill, stroke, mixed, stroke_mixed);
    }
    (fill, stroke, fill_mixed, stroke_mixed)
}

/// The Contextual Task Bar's items with the Artboard tool: Resize, Duplicate, Rearrange (the
/// selected artboards) and Export.
fn artboard_items(items: &mut Vec<Action>) {
    // As in the reference app, the Artboard tool offers to resize, duplicate and export the
    // artboards (<https://community.adobe.com/questions-652/contextual-task-bar-in-illustrator-2025-quick-actions-when-you-need-them-1546580>),
    // and to rearrange them (<https://creativepro.com/managing-artboards-in-illustrator/>).
    items.push((tl!("Resize"), "move-diagonal-2", TASK_BAR_ARTBOARD_OPTIONS, json!({})));
    items.push((tl!("Duplicate"), "copy", TASK_BAR_DUPLICATE_ARTBOARDS, json!({})));
    items.push((tl!("Rearrange"), "dc-rearrange", TASK_BAR_REARRANGE_ARTBOARDS, json!({})));
    items.push((tl!("Export"), "dc-export-for-screens", "file.exportForScreens", json!({})));
}

/// The Contextual Task Bar's link actions for the one selected image or placed document `id`. A `linked` one offers
/// Embed and Edit Original, as Properties offers them ([`crate::place::LinkAction::shown`]; an image placed from a DCS
/// file has no Embed), with Relink between them; an embedded image offers Relink alone. Relink opens the Links
/// panel's Relink dialog for `id`, and is left out where that dialog cannot ask for a file and in the web build.
fn link_items(app: &VectorcraftApp, id: u64, linked: bool, items: &mut Vec<Action>) {
    use crate::place::LinkAction;
    let relink = || (tl!("Relink…"), "link", TASK_BAR_RELINK, json!({ "ids": [id] }));
    // The command's rule leaves Relink out in the web build ([`crate::dialogs::relink::can_ask`]).
    let can_relink = crate::menus::enabled(app, TASK_BAR_RELINK);
    if !linked {
        if can_relink {
            items.push(relink());
        }
        return;
    }
    for action in LinkAction::shown(true, crate::place::is_dcs_image(app, id)) {
        let (icon, cmd) = match action {
            LinkAction::Embed => ("link-2-off", TASK_BAR_EMBED),
            LinkAction::EditOriginal => {
                if can_relink {
                    items.push(relink());
                }
                if !action.enabled(app, id) {
                    continue;
                }
                ("external-link", "links.editOriginal")
            }
            LinkAction::Unembed => continue,
        };
        items.push((action.label(), icon, cmd, json!({ "id": id })));
    }
}

/// The Contextual Task Bar's Center on Top and Center on Bottom, as in the Type menu, for type on a
/// closed path.
fn center_on_path_items(app: &VectorcraftApp, items: &mut Vec<Action>) {
    for (label, icon, id) in
        [(tl!("Center on Top"), "dc-al-top", "type.pathCenter.top"), (tl!("Center on Bottom"), "dc-al-bottom", "type.pathCenter.bottom")]
    {
        if crate::menus::enabled(app, id) {
            items.push((label, icon, id, json!({})));
        }
    }
}

/// The Contextual Task Bar's Fidelity field with the Smooth tool.
const TASK_BAR_FIDELITY: &str = "taskBar.fidelity";

/// The Contextual Task Bar's Constrain button with the Free Transform tool.
const TASK_BAR_CONSTRAIN: &str = "taskBar.constrain";

/// The Contextual Task Bar's Free Transform, Perspective Distort and Free Distort buttons with the Free Transform tool.
const TASK_BAR_TRANSFORM_MODE: &str = "taskBar.transformMode";

/// The Contextual Task Bar's Linear, Angular and Radial choice with the Dimension tool.
const TASK_BAR_DIMENSION_TYPE: &str = "taskBar.dimensionType";

/// The Contextual Task Bar's Embed button for a linked image or placed document.
const TASK_BAR_EMBED: &str = "taskBar.embed";

/// The Contextual Task Bar's Relink button for an image or placed document: the Links panel's Relink dialog.
const TASK_BAR_RELINK: &str = "ui.relinkDialog";

/// The Contextual Task Bar's Image Trace button: a trace with the Default preset.
const TASK_BAR_IMAGE_TRACE: &str = "taskBar.imageTrace";

/// The Contextual Task Bar's Resize button with the Artboard tool: Artboard Options.
const TASK_BAR_ARTBOARD_OPTIONS: &str = "taskBar.artboardOptions";

/// The Contextual Task Bar's Duplicate button with the Artboard tool.
const TASK_BAR_DUPLICATE_ARTBOARDS: &str = "taskBar.duplicateArtboards";

/// The Contextual Task Bar's Rearrange button with the Artboard tool.
const TASK_BAR_REARRANGE_ARTBOARDS: &str = "taskBar.rearrangeArtboards";

/// Whether the task bar shows the action `cmd` as its icon alone (its label names it and is its tooltip).
fn icon_only(cmd: &str) -> bool {
    matches!(cmd, TASK_BAR_TO_CORNER | TASK_BAR_TO_SMOOTH)
}

/// The Contextual Task Bar's Convert Selected Anchor Points to Corner button, for direct-selected
/// anchors or a path selected whole with Direct Selection.
const TASK_BAR_TO_CORNER: &str = "taskBar.toCorner";

/// The Contextual Task Bar's Convert Selected Anchor Points to Smooth button, for direct-selected
/// anchors or a path selected whole with Direct Selection. The bar's Smooth button runs
/// `object.path.smooth` instead.
const TASK_BAR_TO_SMOOTH: &str = "taskBar.toSmooth";

/// The Contextual Task Bar's Unite button for two or more selected objects.
const TASK_BAR_UNITE: &str = "taskBar.unite";

#[cfg(test)]
mod tests {
    use super::{caret_character, forward_caret_after_return, selection_spans_text_lines};
    use craft_geom::{Point, Rect, shapes};

    #[test]
    fn active_caret_character_uses_utf8_boundaries_in_both_directions() {
        let text = "AéB";
        assert_eq!(caret_character(text, 1, 4, 4), Some(3..4));
        assert_eq!(caret_character(text, 1, 4, 1), Some(1..3));
    }

    #[test]
    fn line_identity_distinguishes_lines_even_when_explicit_leading_overlaps_them() {
        let style = vectorcraft_doc::CharStyle { size: 20.0, leading: Some(2.0), ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "one\ntwo", style);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        assert_eq!(layout.lines.len(), 2);
        assert!(layout.lines[1].baseline - layout.lines[0].baseline < layout.lines[0].ascent + layout.lines[0].descent);
        assert_ne!(layout.line_of(0), layout.line_of(4), "byte ranges use actual laid-out line identities instead of a geometric gap threshold");
    }

    #[test]
    fn selected_text_line_identity_respects_exclusive_wrap_boundaries_and_explicit_returns() {
        let style = vectorcraft_doc::CharStyle { size: 20.0, ..Default::default() };
        let mut wrapped = vectorcraft_doc::TextObject::point(Point::ZERO, "one two three", style.clone());
        wrapped.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 100.0)) };
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &wrapped);
        assert!(layout.lines.len() > 1, "the narrow area wraps the text");
        let (start, end) = (layout.lines[0].start, layout.lines[1].start);
        assert_eq!(layout.line_of(start), layout.line_of(end - 1), "the exclusive range ends with its last selected byte on line one");
        assert_ne!(layout.line_of(start), layout.line_of(end), "the exclusive endpoint itself belongs to line two");
        assert!(!selection_spans_text_lines(&layout, start, end), "a range wholly on the first line stays whole at its wrapped boundary");
        assert!(!forward_caret_after_return(&layout, &wrapped.plain_text(), start, end, end), "an automatic wrap is not an explicit return");

        for text in ["one\ntwo", "one\u{2028}two"] {
            let layout =
                vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &vectorcraft_doc::TextObject::point(Point::ZERO, text, style.clone()));
            let end = if text.contains('\u{2028}') { "one\u{2028}".len() } else { "one\n".len() };
            assert!(!selection_spans_text_lines(&layout, 0, end), "the selected return byte remains on the preceding line");
            assert!(forward_caret_after_return(&layout, text, 0, end, end), "a forward caret after an explicit return advances to its next line");
            let ordinary_end = text.len();
            assert!(selection_spans_text_lines(&layout, 0, ordinary_end), "ordinary forward multiline content takes the active-character route");
            assert!(
                !forward_caret_after_return(&layout, text, 0, ordinary_end, ordinary_end),
                "ordinary multiline content does not take the return-caret route"
            );
        }
    }

    #[test]
    fn a_backward_rtl_selection_at_a_return_uses_the_caret_segment() {
        use vectorcraft_doc::{Node, NodeId, NodeKind, TextObject};

        let first = "אבג";
        let value = format!("{first}\nדהו");
        let caret = first.len();
        let end = value.len();
        let text = TextObject::point(Point::new(60.0, 80.0), &value, Default::default());
        let node = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        assert!(layout.lines[layout.line_of(caret)].para_rtl);
        assert!(selection_spans_text_lines(&layout, caret, end));
        assert!(vectorcraft_text::selection_quads(&layout, caret, caret + 1).is_empty(), "the return has no painted quad");
        assert!(!vectorcraft_text::selection_quads(&layout, caret, end).is_empty(), "the rest of the range has a highlight");

        let (top, bottom) = vectorcraft_text::caret_position(&layout, caret);
        assert_ne!(top, bottom);
        let expected = vec![text.xf * top, text.xf * bottom];
        assert_eq!(super::text_selection_points(&node, &text, &layout, (caret, end, caret)), Some(expected));
    }

    #[test]
    fn area_text_fragments_around_a_wrap_share_one_anchor_row() {
        use vectorcraft_doc::{CharStyle, Node, NodeId, NodeKind, TextKind, TextObject, TextWrap, WrapShape};

        let style = CharStyle { size: 20.0, ..Default::default() };
        let mut text = TextObject::point(Point::ZERO, "one two three four five six seven eight nine ten", style);
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 260.0, 160.0)) };
        text.wrap.push(WrapShape {
            path: shapes::rectangle(Rect::new(100.0, -10.0, 160.0, 170.0)),
            member_ends: vec![],
            wrap: TextWrap { offset: 0.0, invert: false },
        });
        let node = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        let row = layout
            .lines
            .windows(2)
            .find(|pair| pair[0].region == pair[1].region && pair[0].baseline == pair[1].baseline)
            .expect("the obstacle splits a row into two real layout fragments");
        let (start, end) = (row[0].start, row[1].end);
        assert!(start < row[1].start && row[1].start < end);
        assert_ne!(layout.line_of(start), layout.line_of(end - 1));
        assert!(!selection_spans_text_lines(&layout, start, end));

        let expected: Vec<_> = vectorcraft_text::selection_quads(&layout, start, end).into_iter().flatten().map(|p| text.xf * p).collect();
        assert!(expected.len() >= 8, "both fragments contribute highlight quads");
        assert_eq!(super::text_selection_points(&node, &text, &layout, (start, end, end)), Some(expected));
    }

    #[test]
    fn a_stationary_text_range_refreshes_after_layout_inputs_change() {
        use super::{VectorcraftApp, json, selected_text_anchor};

        let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
        app.session.prefs.task_bar_follows_text = true;
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let id = app.run("text.create", json!({"x": 60, "y": 80, "text": "one two"})).unwrap()["id"].as_u64().unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
        let first = selected_text_anchor(&mut app).expect("the selected word has an anchor");
        let again = selected_text_anchor(&mut app).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &again), "the same range reuses the point slice");

        // Model a cached miss, as when the requested font supplied no geometry before a layout change.
        let cache = app.canvas.task_bar_text_anchor.as_mut().unwrap();
        let previous = cache.key;
        let (range, points) = cache.points.as_mut().unwrap();
        let range = *range;
        *points = None;
        vectorcraft_text::hyphen::change_language_packs(|| {});
        assert!(selected_text_anchor(&mut app).is_some(), "the same selection gets fresh geometry");
        let cache = app.canvas.task_bar_text_anchor.as_ref().unwrap();
        assert_eq!((cache.key.0, cache.key.1, cache.key.2), (previous.0, previous.1, previous.2));
        assert_eq!(cache.points.as_ref().unwrap().0, range);
        assert_ne!(cache.key.3, previous.3, "the real layout inputs invalidated the cache");

        app.session.prefs.task_bar_follows_text = false;
        assert!(selected_text_anchor(&mut app).is_none(), "the setting off releases the anchor");
        assert!(app.canvas.task_bar_text_anchor.is_none(), "the setting off clears the memoized layout");
        app.session.prefs.task_bar_follows_text = true;
        let rebuilt = selected_text_anchor(&mut app).expect("editing again rebuilds the anchor");
        assert!(app.canvas.task_bar_text_anchor.is_some(), "active editing repopulates the cache");
        let rebuilt_again = selected_text_anchor(&mut app).unwrap();
        assert!(std::sync::Arc::ptr_eq(&rebuilt, &rebuilt_again), "unchanged active editing still reuses the point slice");

        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 3, "caret": 3}));
        assert!(selected_text_anchor(&mut app).is_none(), "a caret with no characters selected releases the anchor");
        assert!(app.canvas.task_bar_text_anchor.is_none(), "no characters selected clears the memoized layout");

        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 3}));
        assert!(selected_text_anchor(&mut app).is_some(), "editing again repopulates the anchor");
        assert!(app.canvas.task_bar_text_anchor.is_some(), "active editing repopulates the cache");
        app.session.set_tool_option("stopEditing", &json!(true));
        assert!(selected_text_anchor(&mut app).is_none(), "ending editing releases the anchor");
        assert!(app.canvas.task_bar_text_anchor.is_none(), "ending editing clears the memoized layout");
    }

    #[test]
    fn fallback_layout_is_reused_for_the_same_text() {
        use std::sync::Arc;
        use vectorcraft_doc::TextObject;

        let first = TextObject::point(Point::ZERO, "task bar unshared range fixture", Default::default());
        let next = TextObject::point(Point::ZERO, "changed task bar fixture", Default::default());
        let mut fallback = None;
        let first_layout = super::task_bar_text_layout(&first, &mut fallback);
        assert!(fallback.is_some(), "the unshared fixture uses the fallback");
        let again = super::task_bar_text_layout(&first, &mut fallback);
        assert!(Arc::ptr_eq(&first_layout, &again));
        let next_layout = super::task_bar_text_layout(&next, &mut fallback);
        assert!(!Arc::ptr_eq(&first_layout, &next_layout));
    }

    #[test]
    fn text_points_drop_a_partial_quad_or_caret_at_the_projection_horizon() {
        use craft_geom::{Affine, Homography};

        let projection = Homography::from_array([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0]).unwrap();
        let horizon = Point::new(-1.0, 22.0);
        let visible = Point::new(0.0, 20.0);
        assert!(projection.apply(horizon).is_none());
        assert!(projection.apply(visible).is_some());

        let partial_quad = [visible, Point::new(1.0, 20.0), Point::new(1.0, 22.0), horizon];
        let visible_quad = [Point::ZERO, Point::new(1.0, 0.0), Point::new(1.0, 2.0), Point::new(0.0, 2.0)];
        assert_eq!(super::text_points_on_page([partial_quad], Affine::IDENTITY, Some(projection)), None);
        assert_eq!(super::text_points_on_page([[visible, horizon]], Affine::IDENTITY, Some(projection)), None);
        assert_eq!(
            super::text_points_on_page([partial_quad, visible_quad], Affine::IDENTITY, Some(projection)),
            Some(vec![Point::ZERO, Point::new(0.5, 0.0), Point::new(0.5, 1.0), Point::new(0.0, 2.0)]),
            "only the complete visible quad contributes to the anchor"
        );
    }

    #[test]
    fn rotated_view_uses_the_projected_text_quad_and_caret_points() {
        use craft::behavior::CanvasView;
        use craft_geom::Affine;
        use vectorcraft_doc::{Node, NodeId, NodeKind, PerspectiveAttachment, TextObject};

        let mut text = TextObject::point(Point::new(60.0, 80.0), "one\ntwo", Default::default());
        text.xf *= Affine::rotate(0.6);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        let xf = text.xf;
        let mut node = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        let mut view = PerspectiveAttachment::new("left", 0.0);
        view.projection = Some([1.0, 0.0, 20.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
        node.extras_mut().perspective = Some(Box::new(view));
        let projection = node.projection().unwrap();
        let selected = vectorcraft_text::selection_quads(&layout, 0, 3).into_iter().flatten().collect::<Vec<_>>();
        let (top, bottom) = vectorcraft_text::caret_position(&layout, 4);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 400.0));
        for (end, points) in [(3, selected), (4, vec![top, bottom])] {
            let flat: Vec<_> = points.iter().map(|point| xf * *point).collect();
            let expected: Vec<_> = flat.iter().map(|point| projection.apply(*point).unwrap()).collect();
            assert_ne!(flat, expected, "the perspective fixture must move the anchor");
            let anchor = super::text_selection_points(&node, &text, &layout, (0, end, end)).unwrap();
            assert_eq!(anchor, expected);

            let first = expected[0];
            let box_on_page = expected.iter().fold(Rect::from_points(first, first), |bounds, point| bounds.union_pt(*point));
            let page_corners = super::corners(box_on_page);
            assert!(
                [-35.0, 35.0].into_iter().any(|rotation| {
                    let view = CanvasView::new(rect, Point::ZERO, 1.0).rotation(rotation);
                    let lowest = |points: &[Point]| points.iter().map(|p| (view.affine() * *p).y).fold(f64::NEG_INFINITY, f64::max);
                    lowest(&page_corners) > lowest(&anchor) + 0.5
                }),
                "a page-aligned box would put the bar too far below this projected text"
            );
        }
    }

    #[test]
    fn curved_type_keeps_the_actual_highlight_quads() {
        use vectorcraft_doc::{Node, NodeId, NodeKind, TextKind, TextObject};

        let mut text = TextObject::point(Point::ZERO, "one two", Default::default());
        text.kind = TextKind::OnPath { path: shapes::ellipse(Rect::new(0.0, 0.0, 250.0, 120.0)), start: 0.0, end: None };
        let node = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        assert!(layout.on_path);
        let expected: Vec<_> = vectorcraft_text::selection_quads(&layout, 0, 3).into_iter().flatten().map(|p| text.xf * p).collect();
        assert!(expected.len() >= 8, "the selection follows more than one glyph on the curve");
        assert_eq!(super::text_selection_points(&node, &text, &layout, (0, 3, 3)), Some(expected));
    }
}
