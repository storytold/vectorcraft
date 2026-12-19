//! Transparency panel: blend mode, opacity (field + slider popup), object/mask thumbnails with the
//! opacity-mask controls (make/release, link, clip, invert; Shift-click the mask to disable it,
//! Alt-click it to view only the mask), Isolate Blending, the three-state Knockout Group (on →
//! neutral → off) and Opacity & Mask Define Knockout Shape; the menu's Page Isolated Blending and
//! Page Knockout Group.

use std::cell::RefCell;
use std::sync::Arc;

use craft::behavior::EditPolicy;
use craft::behavior::IconId;
use craft::behavior::Mixed;
use craft::behavior::item_source::keyed;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, CollectionEvent, EditResponse, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::{List, ListRow, RowEvent, ThumbSize, ThumbTarget};
use craft::ui::menu::PanelRow;
use craft::ui::pickers::Select;
use craft::ui::primitives::{
    ContentPainterCx, IconSpec, LoadFailure, LoadedPicture, PaintShape, Priority, StrokeWidth, ThumbJob, ThumbRender, ThumbRequest, ThumbSource,
    ThumbnailOptions, Thumbnails,
};
use craft::ui::primitives::{Revision, ThumbPaint};
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::{Env, UnitKind};
use craft::ui::style::DataColor;
use craft::ui::text::NumberField;
use egui::{Color32, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Knockout, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_engine::cmd::TransparencyInfo;
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};

use super::{current_paints, current_transparency, live_run, selection_len};
use crate::VectorcraftApp;
use crate::edits::apply_number;
use crate::fields::blend_entries;

/// The command ids of the menu's own rows.
const THUMBNAILS: &str = "ui.transparency.thumbnails";
const OPTIONS: &str = "ui.transparency.options";

/// What the panel remembers between passes: which blocks the menu hid.
#[derive(Clone, Debug, Default)]
pub(crate) struct TransparencyPanel {
    /// The thumbnails and the opacity-mask controls are hidden.
    pub(crate) hide_thumbs: bool,
    /// The Isolate Blending and knockout options are hidden.
    pub(crate) hide_options: bool,
}

/// The cache key of [`state`]: document, revision, selection size and ends, and the picked mesh points.
pub(crate) type StateKey = (u64, u64, usize, Option<NodeId>, Option<NodeId>, Option<Vec<(NodeId, Vec<usize>)>>);

/// The first mask target as the document holds it.
fn first_mask_node(app: &VectorcraftApp) -> Option<Arc<Node>> {
    let st = app.session.active()?;
    app.session.transparency_target().and_then(|id| super::layers::node_arc(&st.doc, id))
}

/// The panel's drawn transparency values and first mask target, recomputed when the document,
/// selection or picked gradient mesh points change. The mask target is the `Arc` the document holds.
pub(crate) fn state(app: &mut VectorcraftApp) -> (TransparencyInfo, Option<Arc<Node>>) {
    let Some(st) = app.session.active() else { return Default::default() };
    let sel = &st.selection.objects;
    let key: StateKey = (st.uid, st.revision, sel.len(), sel.first().copied(), sel.last().copied(), app.session.mesh_points_picked());
    if let Some((k, info, n)) = &app.canvas.transparency_state
        && *k == key
    {
        return (info.clone(), n.clone());
    }
    let info = app.session.transparency_info();
    let first = first_mask_node(app);
    app.canvas.transparency_state = Some((key, info.clone(), first.clone()));
    (info, first)
}

/// Whether the object-only controls apply: while a mask is edited, or when editing a whole object
/// instead of a dynamic symbol part or an Appearance fill or stroke.
fn object_controls(app: &VectorcraftApp, editing: bool) -> bool {
    editing
        || (app.session.appearance_item().is_none()
            && !app.session.active().is_some_and(|st| st.selection.symbol_part.is_some() || st.selection.is_type_paths()))
}

/// The key of one mask-row thumbnail: the masked object, the background it sits on and which picture it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct MaskKey {
    uid: u64,
    /// The object that carries the mask.
    node: NodeId,
    bg: Option<[u8; 4]>,
    /// True: the mask's art. False: the object drawn without its mask.
    own_mask: bool,
}

/// The mask row's pictures, rendered as jobs so a drag never waits for them.
pub(crate) struct MaskThumbs<'a> {
    doc: &'a Arc<Document>,
    revision: u64,
    /// The stroke trimming cache key, whose low bit is the render setting.
    trim: u64,
}

thread_local! {
    static RENDERER: RefCell<vectorcraft_render::Renderer> = RefCell::new(vectorcraft_render::Renderer::new());
}

/// The picture of `obj` (without its mask) or of its mask's art, `px` on a side; `None` when there is nothing to draw.
fn thumb_image(doc: &Arc<Document>, obj: &Node, own_mask: bool, px: u32, bg: Option<[u8; 4]>) -> Option<egui::ColorImage> {
    let bare;
    let n: &Node = if own_mask {
        &obj.extras().mask.as_deref()?.art
    } else if obj.extras().mask.is_some() {
        bare = {
            let mut bare = obj.clone();
            bare.extras_mut().mask = None;
            bare
        };
        &bare
    } else {
        obj
    };
    let img = RENDERER.with(|r| r.borrow_mut().render_node_thumbnail_words_with(doc, n, px.max(8), bg, &super::layers::thumb_options()))?;
    Some(crate::canvas::color_image_owned(img))
}

impl ThumbSource<MaskKey> for MaskThumbs<'_> {
    fn revision(&self, key: &MaskKey, _: &ThumbRequest) -> Revision {
        Revision::of(&(self.revision, key.node, key.bg, key.own_mask, self.trim))
    }

    fn render(&self, key: &MaskKey, request: &ThumbRequest) -> ThumbRender {
        let Some(obj) = super::layers::node_arc(self.doc, key.node) else { return ThumbRender::Blank };
        let (doc, px, bg, own_mask) = (self.doc.clone(), request.side, key.bg, key.own_mask);
        let trim = self.trim & 1 != 0;
        let job: ThumbJob = Box::new(move |_| {
            let img = with_trim_inner_lobes(trim, || thumb_image(&doc, &obj, own_mask, px, bg));
            Ok(img.map_or(LoadedPicture::Blank, LoadedPicture::Image))
        });
        let _: Option<LoadFailure> = None;
        ThumbRender::Later(job)
    }
}

/// The command a click on the mask thumbnail runs: Shift disables or enables the mask, Alt views only
/// the mask, a plain click edits it (none while it is being edited).
fn mask_click(m: &OpacityMask, id: NodeId, mods: craft::keymap::Mods, editing: bool) -> Option<(&'static str, Value)> {
    if mods.shift {
        Some((if m.disabled { "transparency.enableOpacityMask" } else { "transparency.disableOpacityMask" }, json!({})))
    } else if mods.alt {
        Some(("transparency.viewOpacityMask", json!({"id": id.0})))
    } else if !editing {
        Some(("transparency.editOpacityMask", json!({"id": id.0})))
    } else {
        None
    }
}

/// The render request of the mask row's thumbnails: the side `ThumbSize::Large` gives the row's cells
/// (`size.thumb.lg`), in pixels of the screen `ui` shows on.
fn mask_thumb_request(ui: &Ui) -> ThumbRequest {
    ThumbRequest::for_cell(Env::of(ui).tokens.size.thumb.lg, ui.ctx().pixels_per_point())
}

/// The one-row list of the object's and the mask's thumbnails with the mask's link; the events it reported.
fn mask_row(
    app: &VectorcraftApp,
    ui: &mut Ui,
    n: Option<&Arc<Node>>,
    mask: Option<&OpacityMask>,
    editing: bool,
    object: bool,
) -> Vec<CollectionEvent<(), RowEvent>> {
    let Some(st) = app.session.active() else { return vec![] };
    let source = MaskThumbs { doc: &st.doc, revision: st.revision, trim: trim_key() };
    let store = Thumbnails::<MaskKey>::in_context(ui.ctx(), "vc-mask-thumbs", ThumbnailOptions::new());
    let request = mask_thumb_request(ui);
    let state_of = |ui: &Ui, node: NodeId, bg, own_mask| {
        store.state(ui.ctx(), &source, &MaskKey { uid: st.uid, node, bg, own_mask }, &request, Priority::VISIBLE)
    };
    let bg = mask.map(|m| if m.clip != m.invert { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
    let object_state = n.map(|n| state_of(ui, n.id, None, false));
    let mask_state = n.zip(mask).map(|(n, _)| state_of(ui, n.id, bg, true));
    let fill = n.and_then(|_| current_paints(app).0.color()).map(|c| super::c32(&c));
    let paper =
        ThumbPaint::default().paper(craft::ui::style::DataColor::new(if bg == Some([0, 0, 0, 255]) { Color32::BLACK } else { Color32::WHITE }));
    let plain = ThumbPaint::default();
    let (has_mask, disabled) = (mask.is_some(), mask.is_some_and(|m| m.disabled));
    let (store, object_state, mask_state, plain, paper) = (&store, &object_state, &mask_state, &plain, &paper);
    let paint_object = move |cx: &ContentPainterCx, rect: egui::Rect| {
        if !object_state.as_ref().is_some_and(|s| store.paint(cx, rect, s, plain))
            && let Some(c) = fill
        {
            cx.data_shapes([egui::Shape::rect_filled(rect.shrink(rect.width() * 0.2), 0.0, c)]);
        }
    };
    let paint_mask = move |cx: &ContentPainterCx, rect: egui::Rect| {
        if has_mask {
            if let Some(s) = mask_state {
                store.paint(cx, rect, s, paper);
            }
            if disabled {
                let red = DataColor::new(super::swatches::OFF_MARK);
                cx.with_draw(|draw| {
                    for line in [[rect.left_top(), rect.right_bottom()], [rect.right_top(), rect.left_bottom()]] {
                        draw.stroke(&PaintShape::Path(line.to_vec()), StrokeWidth::Thick, red);
                    }
                });
            }
        } else {
            cx.icon(rect, &IconSpec::svg(IconId::new("dc-mask-none")));
        }
    };
    // The list asks for its row in each of its runs.
    let row = || {
        let row = ListRow::new(tl!("Opacity Mask")).thumbnails_only().thumb(ThumbSize::Large, paint_object).extra_thumb(paint_mask);
        let row = match mask {
            Some(m) => row.thumb_link(m.linked, if m.linked { tl!("Unlink the mask") } else { tl!("Link the mask") }),
            None => row,
        };
        row.thumb_target(if editing { ThumbTarget::Extra(0) } else { ThumbTarget::First })
    };
    let keys = [()];
    List::<()>::new(tl!("Opacity mask thumbnails"))
        .select(SelectMode::None)
        .natural_height(true)
        .enabled(object)
        .show_items(ui, &keyed(&keys, |_| ()), &mut |_, _| row())
        .events
}

/// Applies the edits of an Opacity field in percent to what [`super::transparency_target`] names: the art shows each
/// value of a scrub or a wheel run as it comes, and the gesture is one undo step. With nothing selected (`selected` is
/// false) a value sets nothing, and an edit that a deselection canceled still ends its preview. The panel's field and the
/// Control bar's share it.
pub(crate) fn apply_opacity(app: &mut VectorcraftApp, edit: &EditResponse<Option<f64>>, selected: bool) {
    apply_number(app, edit, |app, percent, phase| {
        if selected {
            live_run(app, "Opacity", "transparency.set", json!({ "opacity": percent }), phase);
        }
    });
}

/// The Transparency panel: blend mode and opacity of the selection, or of the Appearance panel's active fill/stroke (whose object-only controls are greyed out), the opacity mask and the knockout options.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    // While editing a mask the panel shows the masked object (the selection is its mask art).
    let (editing, symbol_part) = app.session.active().map_or((false, false), |d| (d.doc.mask_edit.is_some(), d.selection.symbol_part.is_some()));
    let (info, n) = state(app);
    let has = n.is_some();
    let (isolate, knockout_shape) = (info.isolate.unwrap_or(false), info.knockout_shape.unwrap_or(false));
    // The masked object's or selected symbol part's values take precedence over an Appearance item.
    // Mixed target values show blank, and an empty selection shows the defaults for new art.
    let item = (!editing && !symbol_part).then(|| app.session.appearance_item()).flatten().and_then(|_| current_transparency(app));
    let object = object_controls(app, editing);
    let type_paths = app.session.active().is_some_and(|st| st.selection.is_type_paths());
    let editable = has && (editing || symbol_part || !type_paths || item.is_some());
    let (op, blend) = match item {
        None if type_paths && !editing => (None, None),
        Some((o, b)) => (Some(o), Some(b)),
        None if has => (info.opacity.map(|o| (o / 100.0) as f32), info.blend),
        None => (Some(1.0), Some(vectorcraft_color::BlendMode::Normal)),
    };
    let (mut shown_blend, blend_before) = (blend.map_or(Mixed::Mixed, Mixed::Same), blend.map_or(Mixed::Mixed, Mixed::Same));
    let entries = blend_entries();
    let target = super::transparency_target(app);
    let mut opacity = None;
    Row::new().fill_width().show(ui, |ui, _| {
        Select::new(tl!("Blend Mode"), Bind::bound_mixed(&mut shown_blend).policy(EditPolicy::OnCommit), &entries)
            .sizing(Sizing::FillWidth)
            .enabled(editable)
            .show(ui);
        opacity = Field::new(tl!("Opacity"))
            .sizing(Sizing::Content)
            .show(ui, |ui, _| {
                NumberField::new(tl!("Opacity"), Bind::given(op.map(|o| f64::from(o) * 100.0)))
                    .unit_kind(UnitKind::Percent)
                    .range(0.0..=100.0)
                    .popup_slider(0.0..=100.0)
                    .enabled(editable)
                    .edit_target(&target)
                    .show(ui)
                    .edit
            })
            .inner;
    });
    if let (Mixed::Same(b), true) = (&shown_blend, shown_blend != blend_before) {
        app.run("transparency.set", json!({"blend": b.label()})).ok();
    }
    if let Some(opacity) = opacity {
        apply_opacity(app, &opacity, has);
    }
    Divider::horizontal().show(ui);

    let mask = n.as_deref().and_then(|n| n.extras().mask.as_deref());
    let (new_clip, new_invert) = app.session.new_mask_defaults();
    let (mut clip, mut invert) = mask.map_or((new_clip, new_invert), |m| (m.clip, m.invert));
    let (clip_before, invert_before) = (clip, invert);
    // Make Mask is off in isolation mode and pattern editing mode for one object, which it would take into mask editing.
    let can_make = has && !editing && crate::menus::enabled(app, "transparency.makeOpacityMask");
    let (hide_thumbs, hide_options) = (app.ui.transparency_panel.hide_thumbs, app.ui.transparency_panel.hide_options);
    let mut cmds: Vec<(&'static str, Value)> = vec![];
    let mut events = vec![];
    Row::new().show(ui, |ui, _| {
        if !hide_thumbs {
            events = mask_row(app, ui, n.as_ref(), mask, editing, object);
        }
        Stack::new().show(ui, |ui, _| {
            let label = if mask.is_some() { tl!("Release") } else { tl!("Make Mask") };
            let enabled = object && (mask.is_some() || can_make);
            let button = Button::new(label).enabled(enabled).tooltip(tl!("Select the art (and, on top of it, the mask object)")).show(ui);
            if button.clicked() {
                cmds.push((if mask.is_some() { "transparency.releaseOpacityMask" } else { "transparency.makeOpacityMask" }, json!({})));
            }
            let one_unmasked_bitmap = n.as_ref().is_some_and(|node| {
                matches!(&node.kind, NodeKind::Image(_))
                    && app.session.active().is_some_and(|st| matches!(st.selection.subjects(), [id] if *id == node.id))
            });
            if mask.is_none() && one_unmasked_bitmap {
                let gradient = Button::new(tl!("Gradient Mask"))
                    .enabled(object && can_make)
                    .tooltip(tl!("Create an editable opacity gradient over the bitmap"))
                    .show(ui);
                if gradient.clicked() {
                    cmds.push(("transparency.makeOpacityMask", json!({"gradient": true})));
                }
            }
            let with_mask = object && mask.is_some();
            Checkbox::new(Bind::bound(&mut clip)).label(tl!("Clip")).enabled(with_mask).show(ui);
            Checkbox::new(Bind::bound(&mut invert)).label(tl!("Invert Mask")).enabled(with_mask).show(ui);
        });
    });
    if clip != clip_before {
        cmds.push(("transparency.setOpacityMask", json!({"clip": clip})));
    }
    if invert != invert_before {
        cmds.push(("transparency.setOpacityMask", json!({"invert": invert})));
    }
    for event in events {
        match (event, mask, &n) {
            (CollectionEvent::Item(_, RowEvent::ThumbClicked { target: ThumbTarget::First, .. }), _, _) if editing => {
                cmds.push(("transparency.stopEditingOpacityMask", json!({})));
            }
            (CollectionEvent::Item(_, RowEvent::ThumbClicked { target: ThumbTarget::Extra(_), mods, .. }), Some(m), Some(n)) => {
                cmds.extend(mask_click(m, n.id, mods, editing));
            }
            (CollectionEvent::Item(_, RowEvent::LinkToggled { .. }), Some(m), _) => {
                cmds.push(("transparency.setOpacityMask", json!({"linked": !m.linked})));
            }
            _ => {}
        }
    }

    if !hide_options {
        Divider::horizontal().show(ui);
        let enabled = has && object;
        let (mut isolated, mut shape) = (isolate, knockout_shape);
        // Neutral (and mixed) show a dash; a click moves on → neutral → off → on (mixed → on).
        let mut group = match info.knockout {
            Some(Knockout::On) => Mixed::Same(true),
            Some(Knockout::Off) => Mixed::Same(false),
            _ => Mixed::Mixed,
        };
        let group_before = group;
        Checkbox::new(Bind::bound(&mut isolated)).label(tl!("Isolate Blending")).enabled(enabled).show(ui);
        Checkbox::new(Bind::bound_mixed(&mut group)).label(tl!("Knockout Group")).enabled(enabled).show(ui);
        Checkbox::new(Bind::bound(&mut shape)).label(tl!("Opacity & Mask Define Knockout Shape")).enabled(enabled).show(ui);
        if isolated != isolate {
            cmds.push(("transparency.set", json!({"isolate": isolated})));
        }
        if group != group_before {
            cmds.push(("transparency.set", json!({"knockout": info.knockout.map_or(Knockout::On, Knockout::cycle).label()})));
        }
        if shape != knockout_shape {
            cmds.push(("transparency.set", json!({"knockoutShape": shape})));
        }
    }
    if !has && selection_len(app) == 0 {
        Text::new(tl!("No Selection")).shade(Shade::Muted).show(ui);
    }
    for (id, params) in cmds {
        app.run(id, params).ok();
    }
}

/// The menu's opacity-mask rows (label, command, enabled) for the target's `mask`; Make needs a
/// target without one, outside mask editing (`can_make`).
fn mask_items(mask: Option<&OpacityMask>, can_make: bool) -> [(&'static str, &'static str, bool); 4] {
    match mask {
        Some(m) => [
            (tl!("Make Opacity Mask"), "transparency.makeOpacityMask", false),
            (tl!("Release Opacity Mask"), "transparency.releaseOpacityMask", true),
            if m.disabled {
                (tl!("Enable Opacity Mask"), "transparency.enableOpacityMask", true)
            } else {
                (tl!("Disable Opacity Mask"), "transparency.disableOpacityMask", true)
            },
            if m.linked {
                (tl!("Unlink Opacity Mask"), "transparency.unlinkOpacityMask", true)
            } else {
                (tl!("Link Opacity Mask"), "transparency.linkOpacityMask", true)
            },
        ],
        None => [
            (tl!("Make Opacity Mask"), "transparency.makeOpacityMask", can_make),
            (tl!("Release Opacity Mask"), "transparency.releaseOpacityMask", false),
            (tl!("Disable Opacity Mask"), "transparency.disableOpacityMask", false),
            (tl!("Unlink Opacity Mask"), "transparency.unlinkOpacityMask", false),
        ],
    }
}

/// The masked object's mask, also while editing it (the selection then is the mask art), whether the
/// object controls apply, and whether Make is possible. Make's check runs only for an object without a mask, the one
/// case whose rows read it ([`mask_items`]).
fn menu_context(app: &VectorcraftApp) -> (Option<Arc<Node>>, bool, bool) {
    let editing = app.session.active().is_some_and(|d| d.doc.mask_edit.is_some());
    let n = first_mask_node(app);
    let unmasked = n.as_ref().is_some_and(|n| n.extras().mask.is_none());
    let can_make = unmasked && !editing && crate::menus::enabled(app, "transparency.makeOpacityMask");
    (n, object_controls(app, editing), can_make)
}

/// The panel menu's rows: the two view toggles, the opacity-mask commands, the new-mask defaults and the page options.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let command = |id: &str| PanelRow::Command(CommandRef::new(id));
    let (n, _, can_make) = menu_context(app);
    let items = mask_items(n.as_ref().and_then(|n| n.extras().mask.as_deref()), can_make);
    let mut rows = vec![command(THUMBNAILS), command(OPTIONS), PanelRow::Separator];
    rows.extend(items.iter().map(|(_, id, _)| command(id)));
    rows.extend([
        PanelRow::Separator,
        command("transparency.toggleNewMasksClipping"),
        command("transparency.toggleNewMasksInverted"),
        PanelRow::Separator,
        command("transparency.togglePageIsolatedBlending"),
        command("transparency.togglePageKnockoutGroup"),
    ]);
    rows
}

/// The titles, enabled and checked states of the menu's commands.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let panel = &app.ui.transparency_panel;
    states.set(THUMBNAILS, CommandState::new().title(if panel.hide_thumbs { tl!("Show Thumbnails") } else { tl!("Hide Thumbnails") }));
    states.set(OPTIONS, CommandState::new().title(if panel.hide_options { tl!("Show Options") } else { tl!("Hide Options") }));
    let (n, object, can_make) = menu_context(app);
    for (label, id, enabled) in mask_items(n.as_ref().and_then(|n| n.extras().mask.as_deref()), can_make) {
        states.set(id, CommandState::new().title(label).enabled(enabled && object));
    }
    let (clip, invert) = app.session.new_mask_defaults();
    states.set("transparency.toggleNewMasksClipping", CommandState::new().checked(clip));
    states.set("transparency.toggleNewMasksInverted", CommandState::new().checked(invert));
    let page = app.session.active().map(|d| (d.doc.page_isolate, d.doc.page_knockout));
    let (isolate, knockout) = page.unwrap_or_default();
    states.set("transparency.togglePageIsolatedBlending", CommandState::new().enabled(page.is_some()).checked(isolate));
    states.set("transparency.togglePageKnockoutGroup", CommandState::new().enabled(page.is_some()).checked(knockout));
}

/// Runs the panel's own `ui.transparency.*` commands; `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    let panel = &mut app.ui.transparency_panel;
    match id {
        THUMBNAILS => panel.hide_thumbs = !panel.hide_thumbs,
        OPTIONS => panel.hide_options = !panel.hide_options,
        _ => return None,
    }
    Some(Ok(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel_docking::PANEL_MIN_WIDTH;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    fn run_cmd(app: &mut VectorcraftApp, id: &str, p: serde_json::Value) -> serde_json::Value {
        app.session.execute(id, &p).unwrap()
    }

    fn new_app() -> VectorcraftApp {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run_cmd(&mut app, "file.new", json!({"width": 100, "height": 100}));
        app
    }

    fn test_png() -> Vec<u8> {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
        let mut bytes = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        bytes
    }

    #[test]
    fn gradient_mask_requires_one_unmasked_bitmap_target() {
        let mut app = new_app();
        let placed = run_cmd(
            &mut app,
            "file.place",
            json!({"name": "test.png", "dataBase64": vectorcraft_format::base64_encode(&test_png()), "link": false, "rect": [10, 10, 60, 60]}),
        );
        let image = placed["ids"][0].as_u64().unwrap();
        let other = run_cmd(&mut app, "shape.rectangle", json!({"x": 70, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap();
        run_cmd(&mut app, "select.set", json!({"ids": [image, other]}));
        let group = run_cmd(&mut app, "object.group", json!({}))["id"].as_u64().unwrap();
        let layer = app.session.active().unwrap().doc.default_layer().unwrap();
        run_cmd(&mut app, "layer.target", json!({"id": layer.0}));

        let mut panel = Panel::new(app, show);
        assert!(!panel.shows("Gradient Mask"), "a targeted layer is not an image target");
        panel.app().run("select.set", json!({"ids": [image, other]})).unwrap();
        panel.frame();
        assert!(!panel.shows("Gradient Mask"), "a multi-object selection does not offer the image-only action");
        panel.app().run("select.set", json!({"ids": [group]})).unwrap();
        panel.app().run("object.isolate", json!({"id": group})).unwrap();
        panel.app().run("select.set", json!({"ids": [image]})).unwrap();
        panel.frame();
        assert!(panel.shows("Gradient Mask"), "the image target remains visible in isolation");
        assert!(!panel.enabled("Gradient Mask"), "isolation keeps the one-image action disabled like Make Mask");
        panel.app().run("object.exitIsolation", json!({})).unwrap();
        panel.app().run("select.set", json!({"ids": [image]})).unwrap();
        panel.frame();
        assert!(panel.shows("Gradient Mask"), "one unmasked image offers the action");
        assert!(panel.enabled("Gradient Mask"), "leaving isolation restores the eligible action");
    }

    /// A member's mask thumbnail and menu stay on the member while opacity follows the compound.
    #[test]
    fn compound_member_mask_and_drawn_opacity_reach_their_own_controls() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 25, "y": 10, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        let owner = run_cmd(&mut app, "object.compoundPath.make", json!({}))["id"].as_u64().unwrap();
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({"ids": [a]}));
        run_cmd(&mut app, "transparency.stopEditingOpacityMask", json!({}));
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        run_cmd(&mut app, "transparency.set", json!({"opacity": 50}));

        let (info, thumb) = state(&mut app);
        assert_eq!((info.ids, info.opacity), (vec![NodeId(owner)], Some(50.0)));
        let thumb = thumb.expect("the member supplies the mask thumbnail");
        assert_eq!(thumb.id.0, a.as_u64().unwrap());
        assert!(thumb.extras().mask.is_some());
        assert_eq!(menu_context(&app).0.unwrap().id, thumb.id);
    }

    /// The menu's states check Make Opacity Mask only for a first object without a mask: a masked one shows Release,
    /// Disable and Unlink instead, and Make dimmed without its check.
    #[test]
    fn the_menu_checks_make_only_for_an_object_without_a_mask() {
        let mut app = new_app();
        let rectangle = |app: &mut VectorcraftApp, x| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}));
        let masked = rectangle(&mut app, 10)["id"].clone();
        let art = rectangle(&mut app, 12)["id"].clone();
        let plain = rectangle(&mut app, 50)["id"].clone();
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({"ids": [masked, art]}));
        // How many times the states asked for Make's check, and whether Make is enabled.
        let asked = |app: &VectorcraftApp| {
            let mut states = CommandStates::new();
            crate::menus::WHY_OFF_ASKED.with_borrow_mut(Vec::clear);
            menu_states(app, &mut states);
            let make = crate::menus::WHY_OFF_ASKED.take().iter().filter(|a| *a == "transparency.makeOpacityMask").count();
            (make, states.get(&CommandRef::new("transparency.makeOpacityMask")).is_some_and(CommandState::is_enabled))
        };
        run_cmd(&mut app, "select.set", json!({"ids": [masked]}));
        assert_eq!(asked(&app), (0, false), "a masked object: Make is dimmed without its check");
        run_cmd(&mut app, "select.set", json!({"ids": [plain]}));
        assert_eq!(asked(&app), (1, true), "an object without a mask: Make's check runs once");
    }

    #[test]
    fn transparency_shows_each_selected_symbol_parts_values() {
        let mut app = new_app();
        let rectangle = |app: &mut VectorcraftApp, x| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}));
        let left = rectangle(&mut app, 10)["id"].clone();
        let right = rectangle(&mut app, 50)["id"].clone();
        let instance = run_cmd(&mut app, "symbol.new", json!({"name": "Pair", "ids": [left, right], "type": "dynamic"}))["id"].clone();
        run_cmd(
            &mut app,
            "transparency.set",
            json!({"id": instance, "opacity": 75, "blend": "screen", "isolate": true, "knockout": "on", "knockoutShape": true}),
        );
        run_cmd(&mut app, "symbol.instance.setAppearance", json!({"id": instance, "path": [0], "opacity": 50, "blend": "multiply"}));
        run_cmd(&mut app, "paint.setFill", json!({"id": instance, "color": "#123456"}));
        run_cmd(&mut app, "select.set", json!({"ids": [instance]}));

        let object_options = |app: &VectorcraftApp| {
            let info = app.session.transparency_info();
            (info.ids, info.isolate, info.knockout, info.knockout_shape)
        };
        let object = (vec![NodeId(instance.as_u64().unwrap())], Some(true), Some(Knockout::On), Some(true));
        assert_eq!(object_options(&app), object);

        let mut panel = Panel::new(app, show);
        let values = |panel: &Panel| (panel.value_role("Opacity", Role::SPIN_BUTTON), panel.value_role("Blend Mode", Role::COMBO_BOX));
        let whole = (Some("75%".to_owned()), Some("Screen".to_owned()));
        assert_eq!(values(&panel), whole);

        panel.app().run("symbol.instance.selectPart", json!({"id": instance, "path": [0]})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), (Some("50%".into()), Some("Multiply".into())));
        assert_eq!(object_options(&panel.app()), object);
        panel.app().run("appearance.setActiveItem", json!({"index": 0})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), (Some("50%".into()), Some("Multiply".into())));

        panel.app().run("symbol.instance.selectPart", json!({"id": instance, "path": [1]})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), (Some("100%".into()), Some("Normal".into())));
        assert_eq!(object_options(&panel.app()), object);

        panel.app().run("select.set", json!({"ids": [instance]})).unwrap();
        panel.frame();
        assert_eq!(values(&panel), whole);
    }

    #[test]
    fn opacity_field_has_a_visible_label_before_it() {
        let mut app = new_app();
        run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
        let panel = Panel::new(app, show);
        let field = panel.rect_role("Opacity", Role::SPIN_BUTTON);
        let labels: Vec<_> = panel.texts().into_iter().filter(|(t, r)| t.trim_end_matches(':') == "Opacity" && r.right() <= field.left()).collect();
        assert_eq!(labels.len(), 1, "one Opacity label painted before the field at {field:?}: {:?}", panel.texts());
    }

    /// At a panel's width the Blend Mode select, the Opacity label and the Opacity field sit on one line inside the
    /// panel, and the label and the blend mode are painted whole, not cut to an ellipsis.
    #[test]
    fn opacity_label_and_blend_mode_are_painted_whole_on_one_line() {
        for (selected, width) in [(false, 300.0), (false, PANEL_MIN_WIDTH), (true, PANEL_MIN_WIDTH), (true, 300.0)] {
            let mut app = new_app();
            if selected {
                run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
            }
            let mut panel = Panel::new(app, show);
            panel.room(egui::vec2(width, 600.0));
            panel.frame();
            panel.frame();
            let at = format!("object selected: {selected}, {width} pt wide");
            let texts = panel.texts();
            let cut: Vec<_> = panel.elided_texts().into_iter().filter(|t| matches!(t.trim_end_matches(':'), "Opacity" | "Normal")).collect();
            assert!(cut.is_empty(), "{at}: the Opacity label and the blend mode are painted whole: cut {cut:?} of {texts:?}");
            let label =
                texts.iter().find(|(t, _)| t.trim_end_matches(':') == "Opacity").unwrap_or_else(|| panic!("{at}: no Opacity label: {texts:?}")).1;
            let (blend, field) = (panel.rect_role("Blend Mode", Role::COMBO_BOX), panel.rect_role("Opacity", Role::SPIN_BUTTON));
            assert!(
                blend.right() <= label.left() && label.right() <= field.left(),
                "{at}: the select, the label and the field: {blend:?} {label:?} {field:?}"
            );
            assert!(field.right() <= width + 0.5, "{at}: the field stays inside the panel: {field:?}");
            for r in [blend, label] {
                assert!((r.center().y - field.center().y).abs() <= 2.0, "{at}: {r:?} sits on the field's line: {field:?}");
            }
        }
    }

    #[test]
    fn panel_in_mask_editing_mode_shows_and_edits_the_masked_object() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].as_u64().unwrap();
        run_cmd(&mut app, "transparency.set", json!({"opacity": 60}));
        // One object: an empty mask, drawn in editing mode.
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({}));
        run_cmd(&mut app, "shape.ellipse", json!({"x": 0, "y": 0, "width": 30, "height": 30}));
        let mut panel = Panel::new(app, show);
        assert_eq!(panel.value("Opacity").as_deref(), Some("60%"), "the masked object's opacity, not the mask art's");
        assert!(panel.shows("Release"));
        let (info, n) = state(&mut panel.app());
        assert_eq!((info.ids, n.as_ref().map(|n| n.id.0)), (vec![vectorcraft_doc::NodeId(a)], Some(a)));
        // The menu is enabled for the masked object while editing (Make is not).
        let items = mask_items(n.as_ref().and_then(|n| n.extras().mask.as_deref()), false);
        assert_eq!(items.map(|(_, _, on)| on), [false, true, true, true]);
        // The panel's controls run without ids and reach the masked object.
        for (id, p) in [
            ("transparency.setOpacityMask", json!({"clip": false})),
            ("transparency.unlinkOpacityMask", json!({})),
            ("transparency.set", json!({"blend": "Multiply"})),
        ] {
            run_cmd(&mut panel.app(), id, p);
        }
        panel.frame();
        let app = panel.app();
        let st = app.session.active().unwrap();
        let obj = st.doc.node(vectorcraft_doc::NodeId(a)).unwrap();
        let m = obj.extras().mask.as_ref().unwrap();
        assert!(!m.clip && !m.linked && obj.blend == vectorcraft_color::BlendMode::Multiply);
        assert!(st.doc.mask_edit.is_some());
        drop(app);
        // Release leaves editing and puts the drawn mask art back.
        run_cmd(&mut panel.app(), "transparency.releaseOpacityMask", json!({}));
        panel.frame();
        assert!(panel.shows("Make Mask"));
        assert!(panel.app().session.active().unwrap().doc.mask_edit.is_none());
    }

    /// The row of the art and mask thumbnails keeps room for the corner brackets round the thumbnail being edited: all
    /// four brackets are drawn whole inside their clip, not cut to two specks between the thumbnails, for an object
    /// without a mask, for a masked object and while its mask is being edited.
    #[test]
    fn the_mask_row_draws_the_brackets_round_the_edited_thumbnail_whole() {
        let rectangle =
            |app: &mut VectorcraftApp, x| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].clone();
        let brackets = |panel: &mut Panel| {
            let row = panel.rect("Opacity mask thumbnails").expand(8.0);
            panel
                .clipped_shapes()
                .into_iter()
                .filter(|(_, shape)| matches!(shape, egui::Shape::Path(path) if !path.closed && path.points.len() == 3))
                .map(|(clip, shape)| (clip, shape.visual_bounding_rect()))
                .filter(|(_, bounds)| row.contains_rect(*bounds))
                .collect::<Vec<_>>()
        };
        let mut plain = new_app();
        rectangle(&mut plain, 10);
        let mut masked = new_app();
        let object = rectangle(&mut masked, 10);
        let art = rectangle(&mut masked, 12);
        run_cmd(&mut masked, "transparency.makeOpacityMask", json!({"ids": [object, art]}));
        run_cmd(&mut masked, "select.set", json!({"ids": [object]}));
        let mut editing = new_app();
        rectangle(&mut editing, 10);
        run_cmd(&mut editing, "transparency.makeOpacityMask", json!({}));
        for (case, app) in [("no mask", plain), ("a mask", masked), ("editing the mask", editing)] {
            let mut panel = Panel::new(app, show);
            panel.frame();
            let marks = brackets(&mut panel);
            assert_eq!(marks.len(), 4, "{case}: four corner brackets mark the edited thumbnail: {marks:?}");
            for (clip, bounds) in &marks {
                assert!(clip.contains_rect(*bounds), "{case}: the bracket {bounds:?} is drawn whole inside its clip {clip:?}");
            }
        }
    }

    /// Picking other gradient mesh points (which gives the document no new revision) shows their
    /// opacity, the one `transparency.set` changes then.
    #[test]
    fn picking_mesh_points_shows_their_opacity() {
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50}))["id"].clone();
        run_cmd(&mut app, "object.mesh.create", json!({"rows": 2, "cols": 2}));
        run_cmd(&mut app, "object.mesh.setPointColor", json!({"id": a, "index": 0, "opacity": 0.3}));
        run_cmd(&mut app, "paint.setStroke", json!({"color": "#000000"}));
        let v = ViewInfo::default();
        app.session.select_tool("mesh", v).unwrap();
        let click = |app: &mut VectorcraftApp, x: f64, y: f64| {
            for k in [PointerKind::Down, PointerKind::Up] {
                app.session.pointer(&PointerEvent::new(k, x, y), v).unwrap();
            }
        };
        let picked = |app: &VectorcraftApp| app.session.mesh_points_picked().map(|p| p.into_iter().flat_map(|(_, v)| v).collect::<Vec<_>>());
        click(&mut app, 35.0, 10.0);
        assert_ne!(picked(&app), Some(vec![0]), "the click picks the top middle point");
        assert_eq!(picked(&app).map(|v| v.len()), Some(1));
        assert_eq!(state(&mut app).0.opacity, Some(100.0));
        click(&mut app, 10.0, 10.0);
        assert_eq!(picked(&app), Some(vec![0]), "the click picks the top-left point");
        assert_eq!(state(&mut app).0.opacity, Some(30.0), "the newly picked point's opacity");
        // An active Appearance row takes the opacity, so the values are the object's again.
        let rows = app
            .session
            .active()
            .unwrap()
            .selection
            .objects
            .first()
            .map(|id| app.session.active().unwrap().doc.node(*id).unwrap().appearance.items.len());
        assert!(rows.is_some_and(|n| n > 0), "the mesh has its stroke row");
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        assert_eq!(picked(&app), None);
        assert_eq!(app.session.transparency_info().opacity, Some(100.0), "the object's opacity, not the point's");
        assert_eq!(run_cmd(&mut app, "transparency.info", json!({}))["opacity"], json!(100.0));
    }

    #[test]
    fn mixed_values_show_blank() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
        run_cmd(&mut app, "transparency.set", json!({"opacity": 50, "blend": "Screen"}));
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 60, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        let mut panel = Panel::new(app, show);
        let blank = |v: Option<String>| v.is_none_or(|v| v.is_empty());
        // The opacity field is blank, and the blend mode menu has no mode: it reads as mixed.
        assert!(blank(panel.value("Opacity")));
        assert_eq!(panel.value("Blend Mode").as_deref(), Some("Mixed"));
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [a]}));
        panel.frame();
        assert_eq!((panel.value("Opacity").as_deref(), panel.value("Blend Mode").as_deref()), (Some("50%"), Some("Screen")));
        // Nothing selected: the defaults for new art, disabled.
        run_cmd(&mut panel.app(), "select.none", json!({}));
        panel.frame();
        assert_eq!(panel.value("Opacity").as_deref(), Some("100%"), "a percent field reads its number and its unit");
        assert!(panel.shows("No Selection") && !panel.enabled("Opacity"));
    }

    /// An unfinished Opacity expression belongs to the object or Appearance row it was typed for: after the selection
    /// or the active row changes, the field shows the new target's value, even where it is the same, and further
    /// typing starts a new value instead of finishing the old expression.
    #[test]
    fn unfinished_opacity_does_not_reach_a_new_target() {
        use egui::{Key, Modifiers};
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let node = |panel: &Panel, id: &Value| panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
        let shown = |panel: &Panel| panel.value_role("Opacity", Role::SPIN_BUTTON);
        let unfinished = |panel: &mut Panel| {
            panel.click_role("Opacity", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("20+");
        };
        let mut panel = Panel::new(app, show);
        unfinished(&mut panel);
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        panel.frame();
        assert_eq!(shown(&panel).as_deref(), Some("50%"), "the field shows the other object's value");
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!((node(&panel, &a).opacity, node(&panel, &b).opacity), (0.5, 0.01), "the typing gives the other object 1%, not 20+1");

        // The object and its first row both show 100%.
        run_cmd(&mut panel.app(), "transparency.set", json!({"opacity": 100}));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        unfinished(&mut panel);
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": null}));
        panel.frame();
        assert_eq!(shown(&panel).as_deref(), Some("100%"), "the field shows the object's value");
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        let n = node(&panel, &b);
        assert_eq!((n.opacity, n.appearance.items[0].opacity()), (0.01, 1.0), "the object takes 1% and the row keeps 100%");

        // Two parts of a dynamic symbol instance, both at 100%.
        run_cmd(&mut panel.app(), "transparency.set", json!({"ids": [a, b], "opacity": 100}));
        let instance = run_cmd(&mut panel.app(), "symbol.new", json!({"name": "Pair", "ids": [a, b], "type": "dynamic"}))["id"].clone();
        run_cmd(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [0]}));
        unfinished(&mut panel);
        run_cmd(&mut panel.app(), "symbol.instance.selectPart", json!({"id": instance, "path": [1]}));
        panel.frame();
        assert_eq!(shown(&panel).as_deref(), Some("100%"), "the field shows the other part's value");
    }

    /// Types `20+` into the panel's Opacity field without committing it.
    fn unfinished_opacity(panel: &mut Panel) {
        use egui::{Key, Modifiers};
        panel.click_role("Opacity", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
    }

    /// Types `1` and Enter into the panel's focused Opacity field.
    fn finish_opacity(panel: &mut Panel) {
        panel.type_text("1");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    }

    /// The opacity of object `id` in the active document.
    fn opacity_of(panel: &Panel, id: &Value) -> f32 {
        panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().opacity
    }

    /// File › Revert drops an unfinished Opacity expression, though the reverted document has the same object,
    /// with the same opacity, selected again before the next frame.
    #[test]
    fn unfinished_opacity_is_dropped_by_file_revert() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "transparency.set", json!({"ids": [a], "opacity": 50}));
        let dir = vectorcraft_testkit::TempDir::new("opacity-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Opacity.vectorcraft")})).unwrap();
        // An unsaved change for Revert to undo, leaving the rectangle as saved.
        run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}));
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        panel.app().run("file.revert", json!({"confirmed": true})).unwrap();
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [a]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &a), 0.01, "Revert drops the unfinished value: 1%, not 20+1");
    }

    /// Undo drops an unfinished Opacity expression, though the object it takes away and the object made and selected
    /// after it have the same id and opacity.
    #[test]
    fn unfinished_opacity_is_dropped_by_undo() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "edit.undo", json!({}));
        let b = run_cmd(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        assert_eq!(b, a, "the new rectangle has the undone rectangle's id");
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &b), 0.01, "Undo drops the unfinished value: 1%, not 20+1");
    }

    /// A canceled undo group drops an unfinished Opacity expression, though the object it takes away and the object
    /// made and selected after it have the same id and opacity.
    #[test]
    fn unfinished_opacity_is_dropped_by_a_canceled_undo_group() {
        let mut app = new_app();
        run_cmd(&mut app, "edit.undoGroup.begin", json!({}));
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "edit.undoGroup.end", json!({"cancel": true}));
        let b = run_cmd(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        assert_eq!(b, a, "the new rectangle has the canceled group's rectangle's id");
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &b), 0.01, "the canceled group drops the unfinished value: 1%, not 20+1");
    }

    /// Discard Empty Type drops an unfinished Opacity expression when it takes back the step that made the empty
    /// text, though the object made and selected after it has the same id and opacity.
    #[test]
    fn unfinished_opacity_is_dropped_by_discard_empty_type() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "text.create", json!({"x": 10, "y": 40, "text": ""}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "text.discardEmpty", json!({"id": a}));
        let b = run_cmd(&mut panel.app(), "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        assert_eq!(b, a, "the new rectangle has the discarded text's id");
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b]}));
        finish_opacity(&mut panel);
        assert_eq!(opacity_of(&panel, &b), 0.01, "Discard Empty Type drops the unfinished value: 1%, not 20+1");
    }

    /// The same objects selected in another order keep an unfinished Opacity expression.
    #[test]
    fn unfinished_opacity_stays_when_the_same_objects_are_selected_in_another_order() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b, a]}));
        panel.frame();
        finish_opacity(&mut panel);
        assert_eq!((opacity_of(&panel, &a), opacity_of(&panel, &b)), (0.21, 0.21), "both objects take 20+1");
    }

    /// An active Appearance row is a row of the first selected object's stack: the same objects selected in another
    /// order, with the same row index active again, drop an unfinished Opacity expression typed for the first one's row.
    #[test]
    fn unfinished_row_opacity_is_dropped_when_another_object_comes_first() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 30, "height": 30}))["id"].clone();
        let b = run_cmd(&mut app, "shape.rectangle", json!({"x": 50, "y": 0, "width": 30, "height": 30}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        let mut panel = Panel::new(app, show);
        unfinished_opacity(&mut panel);
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [b, a]}));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        finish_opacity(&mut panel);
        let row = |panel: &Panel, id: &Value| {
            panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().appearance.items[0].opacity()
        };
        assert_eq!(row(&panel, &b), 0.01, "the first object's row takes 1%, not 20+1");
    }

    /// Each knockout state and the state a click on the box moves it to.
    #[test]
    fn knockout_states_and_page_group_items() {
        for (start, next) in [("on", "neutral"), ("neutral", "off"), ("off", "on")] {
            let mut app = new_app();
            run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
            run_cmd(&mut app, "transparency.set", json!({"knockout": start}));
            let mut panel = Panel::new(app, show);
            assert!(panel.shows("Opacity & Mask Define Knockout Shape"));
            panel.click("Knockout Group");
            let after = panel.app().session.transparency_info().knockout.map(|k| k.label().to_lowercase());
            assert_eq!(after.as_deref(), Some(next), "from {start}");
        }
        let mut app = new_app();
        run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}));
        let page = |app: &VectorcraftApp| {
            let mut states = CommandStates::new();
            menu_states(app, &mut states);
            ["transparency.togglePageKnockoutGroup", "transparency.togglePageIsolatedBlending"]
                .map(|id| states.get(&CommandRef::new(id)).and_then(CommandState::is_checked) == Some(true))
        };
        assert_eq!(page(&app), [false, false]);
        run_cmd(&mut app, "transparency.togglePageKnockoutGroup", json!({}));
        run_cmd(&mut app, "transparency.togglePageIsolatedBlending", json!({}));
        assert_eq!(page(&app), [true, true]);
    }

    /// The mask row's pictures are rendered at the size of the cells a large thumbnail row draws them in, at
    /// either density and when the app's sizes change `size.thumb.lg`: at least as many pixels as the cell
    /// covers, and less than one request step (16 pixels) more.
    #[test]
    fn mask_thumbnails_render_at_the_size_of_their_cells() {
        use craft::theme::{AppSizes, Size};
        use craft::ui::runtime::env::RootEnv;
        use craft::ui::testing::Fixture;
        use std::cell::Cell;
        use std::rc::Rc;
        let ppp = 2.0;
        let changed = AppSizes::parse(br#"{"all": {"size.thumb.lg": 72}}"#).expect("a size override");
        for density in [Size::Compact, Size::Comfortable] {
            for sizes in [crate::theme::app_sizes(), Arc::new(changed.clone())] {
                let (cell, side) = (Rc::new(Cell::new(None)), Rc::new(Cell::new(None)));
                let (cell_seen, side_seen) = (Rc::clone(&cell), Rc::clone(&side));
                let mut fixture = Fixture::new(move |ui| {
                    side_seen.set(Some(mask_thumb_request(ui).side));
                    let cell_seen = Rc::clone(&cell_seen);
                    let keys = [()];
                    List::<()>::new("Thumbnails").select(SelectMode::None).natural_height(true).show_items(ui, &keyed(&keys, |_| ()), &mut |_, _| {
                        let cell_seen = Rc::clone(&cell_seen);
                        ListRow::new("Row").thumbnails_only().thumb(ThumbSize::Large, move |_: &ContentPainterCx, rect: egui::Rect| {
                            cell_seen.set(Some(rect));
                        })
                    });
                });
                let mut root = RootEnv::new().density(density);
                root.sizes = sizes;
                fixture.root(root).pixels_per_point(ppp);
                fixture.frame(vec![]);
                fixture.frame(vec![]);
                let cell = cell.get().expect("the row draws its thumbnail");
                let (side, covered) = (side.get().expect("the request") as f32, cell.width().max(cell.height()) * ppp);
                assert!(side >= covered && side < covered + 16.0, "{density:?}: a {side} px picture for a {covered} px cell");
            }
        }
    }

    /// The panel's state holds the target as the document holds it, a new one after an edit and
    /// after Undo; the object thumbnail of a masked object draws as the object without its mask.
    #[test]
    fn state_holds_the_documents_node_and_the_object_thumbnail_leaves_out_the_mask() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
        let b = run_cmd(&mut app, "shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({}));
        let held = |app: &VectorcraftApp, id: NodeId| super::super::layers::node_arc(&app.session.active().unwrap().doc, id).expect("held");
        let n = state(&mut app).1.expect("the masked object");
        assert!(n.extras().mask.is_some(), "the object has its mask");
        assert!(Arc::ptr_eq(&n, &held(&app, n.id)), "the node the document holds");
        assert!(Arc::ptr_eq(&state(&mut app).1.expect("cached"), &n), "the cached state gives the same node");
        // The object thumbnail: as a copy with the mask removed draws, not as the masked object.
        let mut bare = (*n).clone();
        bare.extras_mut().mask = None;
        let doc = app.session.active().unwrap().doc.clone();
        let without = thumb_image(&doc, &n, false, 44, None).expect("the object draws");
        assert!(without == thumb_image(&doc, &bare, false, 44, None).expect("the bare object draws"), "the object without its mask");
        assert!(without != thumb_image(&doc, &n, true, 44, None).expect("the mask draws"), "the mask changes the drawing");
        // An edit and its Undo: the state follows the document.
        run_cmd(&mut app, "transparency.set", json!({"opacity": 40}));
        let (info, edited) = state(&mut app);
        let edited = edited.expect("the edited object");
        assert_eq!((info.opacity, edited.opacity), (Some(40.0), 0.4));
        assert!(Arc::ptr_eq(&edited, &held(&app, n.id)) && !Arc::ptr_eq(&edited, &n), "the edited node");
        run_cmd(&mut app, "edit.undo", json!({}));
        let (info, undone) = state(&mut app);
        let undone = undone.expect("the object after Undo");
        assert_eq!((info.opacity, undone.opacity), (Some(100.0), 1.0));
        assert!(Arc::ptr_eq(&undone, &held(&app, n.id)), "the node Undo put back");
    }

    /// The object and mask thumbnails, on a background or none, hold the pixels they were rendered into.
    #[test]
    fn object_and_mask_thumbnails_are_handed_to_their_images_without_a_copy() {
        let mut app = new_app();
        let a = run_cmd(&mut app, "shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50}))["id"].clone();
        let b = run_cmd(&mut app, "shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [a, b]}));
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({}));
        let n = state(&mut app).1.expect("the masked object");
        let doc = app.session.active().unwrap().doc.clone();
        for own_mask in [false, true] {
            for bg in [None, Some([255; 4])] {
                crate::canvas::clear_handed_over();
                let image = thumb_image(&doc, &n, own_mask, 44, bg).expect("the thumbnail draws");
                crate::canvas::assert_handed_over(&image, &format!("mask {own_mask}, background {bg:?}"));
            }
        }
    }

    #[test]
    fn a_highlighted_blend_mode_applies_only_once_it_is_chosen() {
        use egui::{Key, Modifiers};

        let mut app = new_app();
        let id = run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [id]}));
        let mut panel = Panel::new(app, show);
        let state = |panel: &Panel| {
            let app = panel.app();
            (app.session.transparency_info().blend, app.session.active().unwrap().history.undo.len())
        };
        let before = state(&panel);
        assert_eq!(before.0, Some(vectorcraft_color::BlendMode::Normal));
        panel.click_role("Blend Mode", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        assert_eq!(state(&panel), before, "a highlighted blend mode changes nothing");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(state(&panel), before, "Escape leaves the blend mode as it was");
        panel.click_role("Blend Mode", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        panel.frame();
        let (blend, undo) = state(&panel);
        assert_ne!(blend, before.0, "Enter applies the blend mode");
        assert_eq!(undo, before.1 + 1, "the choice is one undo step");
    }
    // Frame transparency regression fixtures.
    fn frame_selection_app() -> (VectorcraftApp, Value) {
        let mut app = new_app();
        let id = run_cmd(&mut app, "text.create", json!({"x": 0, "y": 0, "text": "Hi", "area": {"width": 80, "height": 60}}))["id"].clone();
        run_cmd(&mut app, "appearance.addFill", json!({"ids": [id]}));
        run_cmd(&mut app, "select.typePath", json!({"ids": [id]}));
        run_cmd(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
        (app, id)
    }

    /// Frame transparency needs a paint row; clearing or rejecting a row choice preserves the document.
    #[test]
    fn type_path_review_transparency_controls_require_a_frame_row() {
        let (app, id) = frame_selection_app();
        let mut panel = Panel::new(app, show);
        assert!(!panel.enabled_role("Opacity", Role::SPIN_BUTTON));
        assert!(!panel.enabled("Blend Mode"));
        assert!(!panel.enabled("Isolate Blending"));
        assert!(current_transparency(&panel.app()).is_none());
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        panel.frame();
        assert!(panel.enabled_role("Opacity", Role::SPIN_BUTTON));
        assert!(panel.enabled("Blend Mode"));
        assert!(!panel.enabled("Isolate Blending"));
        let before = panel.app().session.active().unwrap().doc.clone();
        assert!(panel.app().session.execute("appearance.setActiveItem", &json!({"index": 999})).is_err());
        assert_eq!(panel.app().session.active().unwrap().doc, before);
        panel.frame();
        assert!(panel.enabled_role("Opacity", Role::SPIN_BUTTON));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": null}));
        panel.frame();
        assert!(!panel.enabled_role("Opacity", Role::SPIN_BUTTON));
        run_cmd(&mut panel.app(), "select.set", json!({"ids": [id]}));
        panel.frame();
        assert!(panel.enabled_role("Opacity", Role::SPIN_BUTTON));
        assert!(panel.enabled("Isolate Blending"));
    }

    /// Equal row indices on characters and frames still name different editing targets.
    #[test]
    fn type_path_review_transparency_editor_resets_between_paint_owners() {
        use egui::{Key, Modifiers};
        let (mut app, id) = frame_selection_app();
        run_cmd(&mut app, "appearance.setItem", json!({"ids": [id], "index": 0, "opacity": 50}));
        run_cmd(&mut app, "appearance.setItem", json!({"index": 0, "opacity": 50}));
        run_cmd(&mut app, "select.set", json!({"ids": [id]}));
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        let mut panel = Panel::new(app, show);
        panel.click_role("Opacity", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
        run_cmd(&mut panel.app(), "select.typePath", json!({"ids": [id]}));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        panel.frame();
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        let app = panel.app();
        let n = app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap();
        let vectorcraft_doc::NodeKind::Text(t) = &n.kind else { panic!("text") };
        assert_eq!(n.appearance.items[0].opacity(), 0.5);
        assert_eq!(t.type_path_paint.as_ref().unwrap().fill().unwrap().opacity, 0.01, "the new row receives 1%, not 20+1");
    }

    /// The Control bar also disables frame opacity until a paint row is active.
    #[test]
    fn type_path_review_control_bar_requires_a_frame_paint_row() {
        use egui::{Key, Modifiers};
        let (app, id) = frame_selection_app();
        let mut panel = Panel::new(app, crate::chrome::control_bar);
        panel.room(egui::vec2(2400.0, 120.0));
        panel.frame();
        assert!(!panel.enabled_role("Opacity:", Role::SPIN_BUTTON));
        run_cmd(&mut panel.app(), "appearance.setActiveItem", json!({"index": 0}));
        panel.frame();
        assert!(panel.enabled_role("Opacity:", Role::SPIN_BUTTON));
        panel.click_role("Opacity:", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("40");
        panel.key(Key::Enter, Modifiers::NONE);
        let n = panel.app().session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
        let vectorcraft_doc::NodeKind::Text(t) = &n.kind else { panic!("text") };
        assert!(t.type_path_paint.as_ref().unwrap().fill().unwrap().opacity < n.opacity);
        run_cmd(&mut panel.app(), "select.none", json!({}));
        panel.frame();
        assert!(!panel.enabled_role("Opacity:", Role::SPIN_BUTTON));
    }

    /// The Control bar reads the masked object even with a frame row active in its mask.
    #[test]
    fn review11_control_bar_mask_target() {
        let (mut app, object) = frame_selection_app();
        let mask = run_cmd(&mut app, "text.create", json!({"x": 0, "y": 0, "text": "Mask", "area": {"width": 80, "height": 60}}))["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [object, mask]}));
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({}));
        run_cmd(&mut app, "transparency.editOpacityMask", json!({}));
        let frame = run_cmd(&mut app, "text.create", json!({"x": 0, "y": 0, "text": "Hi", "area": {"width": 80, "height": 60}}))["id"].clone();
        run_cmd(&mut app, "select.typePath", json!({"ids": [frame]}));
        run_cmd(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
        run_cmd(&mut app, "appearance.setActiveItem", json!({"index": 0}));
        run_cmd(&mut app, "transparency.set", json!({"opacity": 40}));
        let shown = crate::panels::current_transparency(&app).unwrap();
        assert!((shown.0 - 0.4).abs() < 1e-6);
        let info = app.session.transparency_info();
        assert!((info.opacity.unwrap() - 40.0).abs() < 1e-6);
    }
}
