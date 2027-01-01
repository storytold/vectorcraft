use craft::behavior::{CanvasView, GestureId};
use craft::i18n::WordSet as _;
use craft::ui::bars::BarEdge;
use craft::ui::canvas::CanvasSpace;
use craft::ui::canvas_controls::{CanvasControlWords, TaskBar, TaskBarGrip, TaskBarHang};
use craft::ui::contract::{Bind, Gap};
use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::{Label, WordRows, WordsOverride, with_env};
use craft::ui::runtime::overlay;
use craft_geom::{Point, Rect};
use vectorcraft_doc::NodeKind;
use vectorcraft_doc::text::TextKind;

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
    /// The document points the bar hangs under: the corners of the selection, the picked artboards or the active
    /// artboard, or the canvas's center on a blank canvas out of view.
    pub anchor: Vec<Point>,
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
fn corners(r: Rect) -> Vec<Point> {
    vec![Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)]
}

/// The document points the bar hangs under (the framework hangs it under the lowest of their corners on screen,
/// centred on them, so a rotated view keeps it below): the selected artboards or the selection; on a blank canvas,
/// which has no selection, the active artboard when part of it is in view, else the canvas's center. Empty with
/// nothing to sit under.
fn anchor(app: &mut VectorcraftApp, view: &CanvasView, on_artboards: bool, blank: bool) -> Vec<Point> {
    if blank {
        let board = app.session.active().and_then(|st| {
            let last = st.doc.artboards.len().checked_sub(1)?;
            st.doc.artboards.get(app.view().map_or(0, |v| v.artboard).min(last)).map(|a| a.rect)
        });
        let shown = board.filter(|b| egui::Rect::from_points(&view.quad(*b)).intersects(view.rect));
        return shown.map_or_else(|| vec![view.to_doc(view.rect.center())], corners);
    }
    let bounds = if on_artboards { picked_artboards_bounds(app) } else { app.selection_bounds() };
    bounds.map(corners).unwrap_or_default()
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
            // Ungroup is left out for a group used as a clipping path that Ungroup Keeps Clipping Masks keeps whole.
            // Isolate is left out while Enter Isolation Mode is off, as it is while an opacity mask is edited.
            let actions = [(tl!("Ungroup"), "dc-ungroup", "object.ungroup", none()), (tl!("Isolate"), "dc-isolate", "object.isolate", none())];
            items.extend(actions.into_iter().filter(|(_, _, command, _)| crate::menus::enabled(app, command)));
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
    Some(Offer { actions: items, listed, chips, fonts, fidelity, transform, dimension, anchor: vec![], shape })
}

/// Where the bar hung on the last pass, and what can hold it there.
pub(crate) struct Hung {
    /// The document the bar showed for ([`vectorcraft_engine::DocState::uid`]).
    uid: u64,
    /// The document's count of selection changes ([`vectorcraft_engine::DocState::selections`]) when the bar took its
    /// place.
    selections: u64,
    /// The artboards the bar hung under. Empty for a bar that hung under artwork.
    artboards: Vec<usize>,
    /// The document points the bar hung under ([`Offer::anchor`]).
    points: Vec<Point>,
    /// The overlay layer the bar was drawn in.
    layer: Option<egui::Id>,
    /// The latest edit that a field of the bar began.
    edit: Option<GestureId>,
}

impl Hung {
    /// Whether the bar keeps its place although the art under it can have changed. A live font preview holds the bar of
    /// its document. A menu, list or popover opened from the bar holds it until it closes, and an edit that a field of
    /// the bar began holds it until the edit ends, both only under the selection and the `artboards` the bar took its
    /// place for.
    fn holds(&self, app: &VectorcraftApp, artboards: &[usize]) -> bool {
        let Some(st) = app.session.active().filter(|st| st.uid == self.uid) else { return false };
        let same_art = st.selections == self.selections && self.artboards == artboards;
        app.font_preview_owner.is_some() || (same_art && (self.edit_runs(app) || self.popup_open(app)))
    }

    /// Whether the edit that a field of the bar began is still in progress.
    fn edit_runs(&self, app: &VectorcraftApp) -> bool {
        self.edit
            .is_some_and(|id| app.edit_previews.get(&id).is_some_and(|open| crate::edits::is_open(open, app)) || app.edit_scopes.contains_key(&id))
    }

    /// Whether anything opened from the bar was open on the last pass.
    fn popup_open(&self, app: &VectorcraftApp) -> bool {
        let (Some(ctx), Some(layer)) = (&app.ui_ctx, self.layer) else { return false };
        let opened = overlay::family(ctx, layer);
        overlay::open_popups(ctx).iter().any(|(popup, ..)| opened.contains(popup))
    }
}

/// The edits in progress in the app's fields.
fn edits_in_progress(app: &VectorcraftApp) -> Vec<GestureId> {
    app.edit_previews.keys().chain(app.edit_scopes.keys()).copied().collect()
}

/// Notes what can hold the bar in the place it took in this pass: the overlay `layer` it was drawn in, and the edit one
/// of its fields began, which is not among the edits that were in progress `before` the bar showed.
fn note_holders(app: &mut VectorcraftApp, layer: Option<egui::Id>, before: &[GestureId]) {
    let begun = edits_in_progress(app).into_iter().find(|edit| !before.contains(edit));
    if let Some(hung) = &mut app.canvas.task_bar_anchor {
        hung.layer = layer.or(hung.layer);
        hung.edit = begun.or(hung.edit);
    }
}

/// What the bar offers and where it hangs, for this canvas view; `None` where it shows no bar. An edit from a list,
/// popover or field of the bar changes the bounds of the selected art, and the bar stays where it is until that edit is
/// done ([`Hung::holds`]), so the list row, popover or field stays under the pointer.
pub(crate) fn offered(app: &mut VectorcraftApp) -> Option<Offer> {
    let view = app.canvas_view()?;
    let (mut images, mut smooth) = (app.canvas.images_with_other_art, app.canvas.smooth_paths);
    let offer = offer(app, &mut images, &mut smooth);
    app.canvas.images_with_other_art = images;
    app.canvas.smooth_paths = smooth;
    let mut offer = offer?;
    let on_artboards = app.session.tool_id() == "artboard";
    let blank = !on_artboards && blank_canvas(app);
    let (uid, selections, boards) = app.session.active().map(|st| (st.uid, st.selections, st.doc.artboards.len()))?;
    let artboards = if on_artboards || blank { crate::panels::artboards::picked(app, boards) } else { vec![] };
    let hung = match app.canvas.task_bar_anchor.take() {
        Some(hung) if hung.holds(app, &artboards) => hung,
        _ => Hung { uid, selections, artboards, points: anchor(app, &view, on_artboards, blank), layer: None, edit: None },
    };
    offer.anchor.clone_from(&hung.points);
    app.canvas.task_bar_anchor = (!offer.anchor.is_empty()).then_some(hung);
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
    // The layer the bar is drawn in, and its overlay, which a menu opened from the bar belongs to. A bar without room
    // for its rows only runs its body to measure it.
    let (mut layer, mut opener) = (None, None);
    let edits = edits_in_progress(app);
    let pressed = pressed_layer(ui.ctx());
    let shown = TaskBar::new(tl!("Contextual Task Bar"), &offer.anchor, Bind::bound(&mut local))
        .grip(TaskBarGrip::Bar)
        .member_gap(Gap::Item)
        .hang_gap(TaskBarHang::ClearOfHandles)
        .edge(BarEdge::Accent)
        .more_rows(more_rows(&offer))
        .show(ui, area, |ui, _| {
            if !craft::ui::runtime::measure::active(ui.ctx()) {
                (layer, opener) = (Some(ui.layer_id()), overlay::drawing_parent(ui.ctx()));
            }
            members::show(app, ui, &offer, &members, &mut picked);
        });
    note_holders(app, opener, &edits);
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
    use craft::behavior::EditEvent;
    use vectorcraft_engine::Session;

    use super::{GestureId, VectorcraftApp, edits_in_progress, json, note_holders, offered};
    use crate::edits;

    /// A wheel run over the bar's Font Size field that is kept before its last event no longer holds the bar.
    #[test]
    fn the_task_bar_moves_when_font_size_commits_before_the_wheel_ends() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let id = app.run("text.create", json!({"x": 60, "y": 80, "text": "Hello", "size": 20})).unwrap()["id"].clone();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let before = offered(&mut app).expect("the bar hangs under the selected type").anchor;
        let bounds = app.selection_bounds().unwrap();
        let edits_before = edits_in_progress(&app);
        let wheel = GestureId::new(1);
        edits::apply_number_event(&mut app, &EditEvent::update(wheel, Some(32.0)), &mut |app, size, phase| {
            crate::panels::live_run(app, "Font Size", "text.setStyle", json!({"size": size}), phase);
        });
        note_holders(&mut app, None, &edits_before);
        assert!(app.session.in_interaction());
        assert_ne!(app.selection_bounds().unwrap(), bounds);
        assert_eq!(offered(&mut app).unwrap().anchor, before);

        edits::commit_panel_preview(&mut app, None).unwrap();
        app.sync_views();
        assert!(!app.session.in_interaction());
        assert!(app.edit_previews.contains_key(&wheel), "the wheel has yet to send its final event");
        assert_ne!(offered(&mut app).unwrap().anchor, before);
    }
}
