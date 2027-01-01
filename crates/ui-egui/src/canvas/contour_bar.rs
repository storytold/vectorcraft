//! The Contour bar: a floating bar above the selection while the Contour tool is active. It has the
//! Contour's distance in a number box, its corner style (Sharp, Round or Square) and Bake, which
//! turns the live Contour into plain paths. It acts through `addon.contour.set` and
//! `effect.expandAppearance`, so everything it does is a command with its own undo step.

use craft::behavior::CancelReason;
use craft::behavior::overlay::{Align, Side};
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::Button;
use craft::ui::canvas::CanvasSpace;
use craft::ui::choice::Segmented;
use craft::ui::contract::overlay::{Anchor, Dismiss, Outside, Overlay, Place};
use craft::ui::contract::{Bind, EditResponse, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Text;
use craft::ui::popover::Popover;
use craft::ui::runtime::env::Env;
use craft::ui::style::SurfaceKind;
use craft::ui::text::NumberField;
use craft_geom::Rect;
use egui::{Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_doc::random_transform::num;
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::VectorcraftApp;
use crate::edits::{apply_number, end_preview, keep_events};
use crate::panels::{Live, live_run};

/// The live effect a Contour is made of.
const EFFECT: &str = "path.offsetPath";
/// The corner styles, as the Offset Path effect and the tool's `corners` option name them.
const SHARP: &str = "sharp";
const ROUND: &str = "round";
const SQUARE: &str = "square";

/// A selected Contour's distance and corner style, read from its Offset Path effect.
struct Standing {
    offset: f64,
    corners: &'static str,
}

fn standing(n: &Node) -> Option<Standing> {
    let e = n.appearance.effects.iter().rev().find(|e| e.id == EFFECT)?;
    // An effect that stores no distance draws at 10.
    let offset = num(&e.params, "offset", 10.0);
    let corners = match e.params.get("joins").and_then(Value::as_str) {
        Some("round") => ROUND,
        Some("bevel") => SQUARE,
        _ => SHARP,
    };
    Some(Standing { offset, corners })
}

/// The first selected path or compound path, which the bar shows.
fn selected_shape(app: &VectorcraftApp) -> Option<&Node> {
    let st = app.session.active()?;
    st.selection.objects.iter().filter_map(|id| st.doc.node(*id)).find(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }))
}

/// A Distance edit: what it began with, and the selection its last preview left.
#[derive(Clone, Debug)]
pub(crate) struct DistanceEdit {
    /// The bounds the bar hung over as the edit began, in document points.
    bounds: Rect,
    /// The distance the field showed as the edit began: 0 over a shape that is no Contour yet.
    offset: f64,
    /// The objects selected after the last preview: the new Contours, where it made any.
    selected: Vec<NodeId>,
}

/// What the Distance field edits: the document's uid, how many times File › Revert and Undo or Redo replaced its
/// content, and the selected objects.
type DistanceTarget = Option<((u64, u64, u64), Vec<NodeId>)>;

/// The [`DistanceTarget`] of the active document. While the selection is the one an edit's preview left, its objects are
/// the ones the edit began with: the preview of a new Contour selects that Contour, and the edit goes on. A selection
/// made by anything else meanwhile is a new target.
fn distance_target(app: &VectorcraftApp) -> DistanceTarget {
    let st = app.session.active()?;
    let previewed = app.canvas.contour_edit.as_ref().is_some_and(|edit| edit.selected == st.selection.objects);
    let selection = st.interaction.as_ref().filter(|_| previewed).map_or(&st.selection, |it| &*it.selection);
    Some(((st.uid, st.reverts, st.history_restores), selection.objects.clone()))
}

/// Applies the edits of the Distance field to the selected shapes: the canvas shows the Contour at each value of a
/// scrub or a wheel run as it comes, and the gesture is one undo step. `began` is what the edit began with: a value back
/// at its distance leaves the shapes as they were, with no Contour where there was none.
fn apply_distance(app: &mut VectorcraftApp, edit: &EditResponse<Option<f64>>, began: &DistanceEdit, corners: &str) {
    let mut start = began.offset;
    apply_number(app, edit, |app, offset, phase| {
        if (offset - start).abs() <= 1e-9 {
            end_preview(app, CancelReason::Dismissed);
        } else {
            live_run(app, "Contour", "addon.contour.set", json!({"offset": offset, "corners": corners}), phase);
        }
        let previewed = app.session.active().filter(|st| st.interaction.is_some());
        app.canvas.contour_edit = previewed.map(|st| DistanceEdit { selected: st.selection.objects.clone(), ..began.clone() });
        if phase == Live::Released {
            start = offset;
        }
    });
}

/// The Contour bar, over the selection's top edge (under it when the top is off the canvas).
pub(super) fn contour_bar(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) {
    if app.session.tool_id() != "contour" {
        return;
    }
    let Some(b) = app.selection_bounds() else { return };
    let Some(shape) = selected_shape(app) else { return };
    let stand = standing(shape);
    let tool_corners = app.session.tool_options().get("corners").and_then(Value::as_str).unwrap_or(SHARP).to_string();
    let corners = stand.as_ref().map_or_else(|| [SHARP, ROUND, SQUARE].into_iter().find(|c| *c == tool_corners).unwrap_or(SHARP), |s| s.corners);
    let shown = stand.as_ref().map_or(0.0, |s| s.offset);
    // A grown Contour reaches past the outline it was made from: keep the bar clear of it.
    let b = b.inflate(shown.max(0.0), shown.max(0.0));
    if !app.session.in_interaction() {
        app.canvas.contour_edit = None;
    }
    // While a Distance edit runs the bar stays where the edit began: following the growing Contour, it would leave the
    // pointer that turns the wheel over the field.
    let began = app.canvas.contour_edit.clone().unwrap_or(DistanceEdit { bounds: b, offset: shown, selected: vec![] });

    let gap = Env::of(ui).tokens.space.gap.section;
    let selection = egui::Rect::from_points(&space.view.quad(began.bounds));
    // The gap is part of the anchor, so the bar keeps it above the selection and below it after a flip.
    let hung = selection.expand2(vec2(0.0, gap));
    let area = super::bar_area(app, ui, space.view.rect);
    // A canvas this small has no room for the bar.
    if !area.is_positive() {
        return;
    }
    let corner_entries = [Entry::new(SHARP, tl!("Sharp")), Entry::new(ROUND, tl!("Round")), Entry::new(SQUARE, tl!("Square"))];

    let mut run: Option<(&str, Value)> = None;
    let mut corner_pick: Option<&'static str> = None;
    let mut distance = None;
    let target = distance_target(app);
    let _ = Popover::new(tl!("Contour"), Bind::given(true))
        .content_surface()
        .overlay(|_| {
            Overlay::floating().modeless().bounds(area).place(Place::anchored(Anchor::Rect(hung), Side::Above, Align::Center).flipping_across())
        })
        .dismiss(Dismiss::new().outside(Outside::Keep))
        .escape(false)
        .show(ui, |ui, _| {
            let _ = Bar::new(tl!("Contour"), BarKind::Tool).surface(SurfaceKind::Floating).show(ui, |ui, _| {
                let _ = Text::new(tl!("Contour")).show(ui);
                let field = NumberField::new(tl!("Distance"), Bind::given(Some(shown))).unit("pt").range(-1e5..=1e5).step(0.5);
                keep_events(&mut distance, field.edit_target(&target).show(ui).edit);
                let pick = Segmented::new(tl!("Corners"), Bind::given(corners), &corner_entries).show(ui);
                corner_pick = pick.events.committed().copied();
                let bake = Button::new(tl!("Bake")).enabled(stand.is_some()).tooltip(tl!("Turn the Contour into plain paths")).show(ui);
                if bake.clicked() {
                    run = Some(("effect.expandAppearance", json!({})));
                }
            });
        });
    // The distance comes first: a corner style or Bake run inside its preview would go with it.
    if let Some(edit) = distance {
        apply_distance(app, &edit, &began, corners);
    }
    if let Some(id) = corner_pick {
        // The tool keeps the style for the next Contour; a selected Contour changes now.
        let mut result = app.run("tool.setOption", json!({"key": "corners", "value": id}));
        if result.is_ok()
            && let Some(s) = selected_shape(app).and_then(standing)
        {
            result = app.run("addon.contour.set", json!({"offset": s.offset, "corners": id}));
        }
        if let Err(e) = result {
            app.status(e);
        }
    }
    if let Some((cmd, params)) = run
        && let Err(e) = app.run(cmd, params)
    {
        app.status(e);
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use vectorcraft_doc::{Appearance, Effect};

    use super::*;

    /// The bar shows the distance that the effect draws with, also when a file stores it as text or not at
    /// all.
    #[test]
    fn the_bar_shows_the_distance_its_effect_draws() {
        let mut n = Node::path(NodeId(10), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
        assert!(standing(&n).is_none());
        for (params, offset) in [(json!({"offset": -3}), -3.0), (json!({"offset": "12 pt"}), 12.0), (json!({}), 10.0)] {
            n.appearance.effects = vec![Effect { id: EFFECT.into(), params, visible: true }];
            assert_eq!(standing(&n).map(|s| (s.offset, s.corners)), Some((offset, SHARP)));
        }
    }
}
