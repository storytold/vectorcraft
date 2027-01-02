//! The ruler guides on the canvas: the document's vertical and horizontal guides shown through the
//! `Guides` control, which only draws them, and its angled guides drawn as lines across the view
//! ([`Angled`]). Moving and deleting them stays with the tools
//! ([`vectorcraft_tools::rulerguide`]), so the pointer reaches the tool.

use craft::behavior::Axis;
use craft::behavior::kurbo::Point as DocPoint;
use craft::theme::{Rgba, Tokens};
use craft::ui::canvas::{CanvasSpace, Guide, GuideKey, GuideLine};
use craft::ui::canvas_controls::Guides;
use craft::ui::contract::{Bind, Show as _};
use craft::ui::runtime::env::Env;
use egui::{Color32, Shape, Stroke, Ui};

use super::BodyKind;
use crate::VectorcraftApp;
use crate::doc_windows::Win;

/// A selected angled guide: pure blue in both modes, whatever colour the guides have, as the selected
/// straight guide craft-libs draws.
const SELECTED_GUIDE: Rgba = Rgba::rgb(0x00, 0x00, 0xff);

/// The guides of one document as shown: the guides, the selected keys and the key guide (Align to
/// Key Object). `None` while guides are hidden (Hide Guides, Trim View) or presenting.
pub(super) type Shown = (Vec<Guide>, Vec<GuideKey>, Option<GuideKey>);

/// The vertical and horizontal ruler guides of document `st` as the control takes them (the
/// angled ones are [`angled`]'s). A guide on a hidden layer hides with it. An artboard guide of an
/// artboard with a guide label ([`vectorcraft_doc::Artboard::guide_label`]) takes the label's
/// colour; the others the guide preference's colour, all in the guide preference's style.
pub(super) fn shown(app: &VectorcraftApp, st: &vectorcraft_engine::DocState, t: &Tokens) -> Option<Shown> {
    if !app.ui.view.guides_shown() || app.ui.screen_mode >= 3 {
        return None;
    }
    let doc = &st.doc;
    let prefs = &app.session.prefs;
    let rgb = |c: Color32| Rgba::rgb(c.r(), c.g(), c.b());
    let color = guide_color(prefs, t);
    let line = if prefs.guide_style == "dots" { GuideLine::Dots } else { GuideLine::Solid };
    let labels = guide_labels(doc);
    let guides = doc
        .ruler_guides()
        .iter()
        .filter(|g| doc.guide_shown(g) && g.slant().is_none())
        .filter_map(|g| {
            let id = g.id?;
            let mut guide = Guide::new(GuideKey::new(id.0), if g.vertical { Axis::Y } else { Axis::X }, g.pos);
            guide.span = doc.guide_effective_span(g);
            guide.color = Some(g.artboard.and_then(|a| labels.get(&a)).map_or(color, |&c| rgb(c)));
            guide.line = line;
            guide.locked = !doc.guide_editable(g);
            Some(guide)
        })
        .collect();
    let selected = st.selection.guides.iter().map(|id| GuideKey::new(id.0)).collect();
    Some((guides, selected, st.selection.key_guide.map(|id| GuideKey::new(id.0))))
}

/// The ruler guides' colour (Preferences › Guides & Grid), the theme's guide colour when the
/// preference does not parse.
pub(super) fn guide_color(prefs: &vectorcraft_engine::Prefs, t: &Tokens) -> Rgba {
    vectorcraft_color::Color::from_hex(&prefs.guide_color).map_or(t.color.overlay.guide, |c| {
        let c = crate::panels::c32(&c);
        Rgba::rgb(c.r(), c.g(), c.b())
    })
}

/// Shows the guides of window `win`'s document over the canvas, with the guide a ruler drag places
/// in this pass, which the control reads from the canvas. The control is display-only in every
/// body: guide editing is the tools' one mechanism, so it reports no edit.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, win: Win, _kind: BodyKind) {
    let Some(st) = app.session.documents().get(win.0) else { return };
    let env = Env::of(ui);
    let Some((mut guides, selected, key)) = shown(app, st, env.tokens.tokens()) else { return };
    // The edits of a display-only control are none: the local copy is dropped.
    let control = Guides::new(tl!("Ruler guides"), super::canvas_id(win), Bind::bound(&mut guides)).selected_guides(&selected).interactive(false);
    match key {
        Some(key) => control.key_guide(key),
        None => control,
    }
    .show_at(ui, space.view.rect);
    let painter = ui.painter_at(space.view.rect);
    let canvas = super::canvas_id(win);
    for line in angled(app, st, env.tokens.tokens()) {
        if let Some((a, b)) = line.across(space) {
            let (a, b) = (space.view.to_screen(DocPoint::new(a.x, a.y)), space.view.to_screen(DocPoint::new(b.x, b.y)));
            if line.dots {
                painter.extend(Shape::dotted_line(&[a, b], line.color, line.gap, line.width));
            } else {
                painter.line_segment([a, b], Stroke::new(line.width, line.color));
            }
            let bounds = egui::Rect::from_two_pos(a, b).expand(line.width / 2.0).intersect(painter.clip_rect());
            if let Some(id) = line.guide.id
                && bounds.is_positive()
            {
                let id = canvas.with(("angled guide", id.0));
                ui.ctx().register_accesskit_parent(id, canvas);
                ui.ctx().accesskit_node_builder(id, |node| {
                    node.set_role(egui::accesskit::Role::GraphicsObject);
                    node.set_label(tl!("Angled Guide"));
                    node.set_selected(line.selected);
                    if app.session.guides_locked() || !st.doc.guide_editable(&line.guide) {
                        node.set_read_only();
                    }
                    node.set_bounds(egui::accesskit::Rect {
                        x0: bounds.min.x.into(),
                        y0: bounds.min.y.into(),
                        x1: bounds.max.x.into(),
                        y1: bounds.max.y.into(),
                    });
                });
            }
        }
    }
}

/// An angled ruler guide as the canvas draws it: a straight line at its angle, across the drawing
/// area on a standard canvas (an artboard guide across its artboard, edge to edge on an infinite
/// canvas), in its colour (the selection's when selected), thicker as the key guide, and dotted in
/// the Dots guide style.
pub(super) struct Angled {
    pub(super) guide: vectorcraft_doc::Guide,
    /// Where it runs along its line ([`vectorcraft_doc::Document::guide_effective_span`]); None: edge to edge.
    pub(super) span: Option<(f64, f64)>,
    pub(super) color: Color32,
    pub(super) width: f32,
    pub(super) dots: bool,
    selected: bool,
    gap: f32,
}

impl Angled {
    /// The ends of the stretch of the guide's line the view `space` shows, in document points; None
    /// when the view shows none of it.
    pub(super) fn across(&self, space: &CanvasSpace) -> Option<(vectorcraft_doc::geom::Point, vectorcraft_doc::geom::Point)> {
        let v = space.view.visible();
        let (lo, hi) = self.guide.within(vectorcraft_doc::geom::Rect::new(v.x0, v.y0, v.x1, v.y1))?;
        // A span from infinity to minus infinity (an artboard guide that misses its artboard) leaves nothing.
        let (lo, hi) = self.span.map_or((lo, hi), |(a, b)| (lo.max(a), hi.min(b)));
        (lo <= hi).then(|| (self.guide.point_at(lo), self.guide.point_at(hi)))
    }
}

/// The angled ruler guides of document `st` that show, as the canvas draws them ([`Angled`]);
/// none while guides are hidden (Hide Guides, Trim View) or presenting.
pub(super) fn angled(app: &VectorcraftApp, st: &vectorcraft_engine::DocState, t: &Tokens) -> Vec<Angled> {
    if !app.ui.view.guides_shown() || app.ui.screen_mode >= 3 {
        return vec![];
    }
    let doc = &st.doc;
    let prefs = &app.session.prefs;
    let rgb = |c: Rgba| Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3]);
    let color = rgb(guide_color(prefs, t));
    let labels = guide_labels(doc);
    doc.ruler_guides()
        .into_iter()
        .filter(|g| doc.guide_shown(g) && g.slant().is_some())
        .map(|g| {
            let key = g.id.is_some() && g.id == st.selection.key_guide;
            let selected = key || g.id.is_some_and(|id| st.selection.guides.contains(&id));
            let color = if selected { rgb(SELECTED_GUIDE) } else { g.artboard.and_then(|a| labels.get(&a).copied()).unwrap_or(color) };
            let span = doc.guide_effective_span(&g);
            Angled {
                guide: g,
                span,
                color,
                width: if key { t.stroke.medium } else { t.stroke.thin },
                dots: prefs.guide_style == "dots",
                selected,
                gap: t.stroke.dash_gap,
            }
        })
        .collect()
}

/// The guide label colors of `doc`'s artboards that have one, by artboard id.
pub(super) fn guide_labels(doc: &vectorcraft_doc::Document) -> std::collections::HashMap<u32, Color32> {
    doc.artboards
        .iter()
        .filter_map(|a| {
            let [r, g, b] = a.guide_label?.rgb();
            Some((a.id, Color32::from_rgb(r, g, b)))
        })
        .collect()
}

#[cfg(test)]
mod tests;
