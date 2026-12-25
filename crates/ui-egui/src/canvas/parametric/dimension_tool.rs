//! Repeated, geometry-first distance placement. Selection stays independent:
//! only a completed inline edit changes the document or adds an undo step.
use super::{CanvasSpace, Distance, Document, Editor, Part, Pick, Pos2, Stage, Ui, Value, VectorcraftApp, json, model, start};
use egui::{Color32, CursorIcon, Stroke};

#[derive(Clone, Copy, Default)]
pub(super) struct DimensionTool {
    first: Option<Pick>,
}

pub(super) fn activate(app: &mut VectorcraftApp) -> Result<Value, String> {
    if !app.sketch.dimensioning() {
        if !matches!(app.session.tool_id(), "selection" | "directSelection") {
            app.try_select_tool("selection")?;
        }
        app.sketch.cancel();
        app.sketch.hint_status = app.ui.status_sets;
        app.sketch.dimension = Some(DimensionTool::default());
    }
    Ok(json!({"active":true}))
}

impl DimensionTool {
    pub(super) fn hint(self) -> String {
        if self.first.is_some() {
            tl!("Dimension · Click the second point. Esc exits.").to_string()
        } else {
            tl!("Dimension · Click a line or the first of two points. Esc exits.").to_string()
        }
    }

    fn hit(self, doc: &Document, space: &CanvasSpace, at: Pos2) -> Option<Pick> {
        let p = space.view.to_doc(at);
        // At an endpoint the vertex wins over its incident edges. Once a
        // vertex is held, a miss must never turn the next line into a length.
        if let Some(point) = model::hit(doc, p, 5.25 / space.view.zoom, true, &[]) {
            return (Some(point) != self.first).then_some(point);
        }
        if self.first.is_some() {
            return None;
        }
        let line = model::hit(doc, p, 7. / space.view.zoom, false, &[])?;
        model::display::segment(doc, line).map(|_| line)
    }

    pub(super) fn click(mut self, app: &mut VectorcraftApp, space: &CanvasSpace, at: Pos2) {
        let Some(s) = app.session.active() else { return };
        let Some(hit) = self.hit(&s.doc, space, at) else { return };
        let picks = if let Some(first) = self.first.take() {
            vec![first, hit]
        } else if matches!(hit.part, Part::Anchor(_) | Part::Center) {
            self.first = Some(hit);
            app.sketch.dimension = Some(self);
            return;
        } else {
            vec![hit]
        };
        app.sketch.dimension = Some(self);
        start(app, Distance, picks, None);
    }

    pub(super) fn show(self, ui: &Ui, space: &CanvasSpace, doc: &Document, ed: Option<&Editor>) {
        let bounds = space.view.rect;
        let hover =
            ui.input(|i| i.pointer.hover_pos()).filter(|&p| bounds.contains(p) && ui.ctx().layer_id_at(p).is_none_or(|id| id == ui.layer_id()));
        if hover.is_some() && ed.is_none_or(|ed| matches!(ed.stage, Stage::Preview | Stage::Place)) {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let Some(ed) = ed
            && !matches!(ed.stage, Stage::Preview | Stage::Place)
        {
            return;
        }
        let hover_pick = if ed.is_none() { hover.and_then(|at| self.hit(doc, space, at)) } else { None };
        let painter = ui.painter().with_clip_rect(bounds);
        let accent = ui.visuals().selection.bg_fill;
        let screen = |p| space.view.to_screen(p);
        for pick in self.first.into_iter().chain(hover_pick).chain(ed.into_iter().flat_map(|e| e.picks.iter().copied())) {
            if let Some((a, b)) = model::display::segment(doc, pick) {
                painter.line_segment([screen(a), screen(b)], Stroke::new(2.5, accent));
            } else if let Some(p) = model::location(doc, pick) {
                painter.circle(screen(p), 5., accent, Stroke::new(1.5, Color32::WHITE));
            }
        }
    }
}
