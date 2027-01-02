//! Transparency panel: blend mode, opacity (field + slider popup), object/mask thumbnails with the
//! opacity-mask controls (make/release, link, clip, invert; Shift-click the mask to disable it,
//! Alt-click it to view only the mask), Isolate Blending, the three-state Knockout Group (on →
//! neutral → off) and Opacity & Mask Define Knockout Shape; the menu's Page Isolated Blending and
//! Page Knockout Group.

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
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Document, Knockout, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_engine::cmd::TransparencyInfo;
use vectorcraft_render::effects::stroke::{trim_key, with_trim_inner_lobes};

use super::{current_paints, live_run, selection_len};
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

/// The cache key of [`state`]: document, revision, selection size and ends, the picked mesh points and the active
/// Appearance row.
pub(crate) type StateKey = (u64, u64, usize, Option<NodeId>, Option<NodeId>, Option<Vec<(NodeId, Vec<usize>)>>, Option<usize>);

/// The first mask target as the document holds it.
fn first_mask_node(app: &VectorcraftApp) -> Option<Arc<Node>> {
    let st = app.session.active()?;
    app.session.transparency_target().and_then(|id| super::layers::node_arc(&st.doc, id))
}

/// The entry of the cache that [`state`] and [`shown`] read, brought up to date. `None` without a document.
fn cached(app: &mut VectorcraftApp) -> Option<&(StateKey, TransparencyInfo, Option<Arc<Node>>)> {
    let st = app.session.active()?;
    let sel = &st.selection.objects;
    let (points, row) = (app.session.mesh_points_picked(), app.session.appearance_item());
    let key: StateKey = (st.uid, st.revision, sel.len(), sel.first().copied(), sel.last().copied(), points, row);
    if app.canvas.transparency_state.as_ref().is_none_or(|(k, ..)| *k != key) {
        app.canvas.transparency_state = Some((key, app.session.transparency_info(), first_mask_node(app)));
    }
    app.canvas.transparency_state.as_ref()
}

/// The panel's drawn transparency values and first mask target, recomputed when the document, selection, picked
/// gradient mesh points or active Appearance row change. The mask target is the `Arc` the document holds.
pub(crate) fn state(app: &mut VectorcraftApp) -> (TransparencyInfo, Option<Arc<Node>>) {
    cached(app).map(|(_, info, first)| (info.clone(), first.clone())).unwrap_or_default()
}

/// What the Opacity and Blend Mode controls of the panel and of the Control bar show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shown {
    /// In percent. `None` while the edited art differs, and for type paths without an active Appearance row.
    pub(crate) opacity: Option<f64>,
    /// `None` in the same cases.
    pub(crate) blend: Option<BlendMode>,
    /// Whether there is art to edit.
    pub(crate) editable: bool,
}

/// The values of what `transparency.set` edits: the object whose mask is edited, else the selected symbol part, else
/// the active Appearance row, else the picked gradient mesh points (their opacity), else the object, group or layer
/// targeted in the Layers panel, else the selected objects. With none of these, the values are those of new art. The
/// active row of several type paths stands for the matching row of each, which can differ. The active row of several
/// objects is the first object's, and only rows equal to it change.
pub(crate) fn shown(app: &mut VectorcraftApp) -> Shown {
    // Whether type paths are selected. `None` while a mask or a symbol part is edited: neither has rows.
    let with_rows = app.session.active().filter(|st| st.doc.mask_edit.is_none() && st.selection.symbol_part.is_none());
    let type_paths = with_rows.map(|st| st.selection.is_type_paths());
    let row = (type_paths == Some(false)).then(|| app.session.appearance_item_transparency()).flatten();
    let editable = type_paths != Some(true) || app.session.appearance_item().is_some();
    let Some((_, info, Some(_))) = cached(app) else {
        return Shown { opacity: Some(100.0), blend: Some(BlendMode::Normal), editable: false };
    };
    match row {
        // Rounded to hundredths of a percent, as the values of objects are.
        Some((opacity, blend)) => Shown { opacity: Some((f64::from(opacity) * 10_000.0).round() / 100.0), blend: Some(blend), editable },
        None => Shown { opacity: info.opacity, blend: info.blend, editable },
    }
}

/// Whether the object-only controls apply: while a mask is edited, or when editing a whole object
/// instead of a dynamic symbol part or an Appearance fill or stroke.
fn object_controls(app: &VectorcraftApp, editing: bool) -> bool {
    editing
        || (app.session.edited_appearance_item().is_none()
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

/// Keeps the pictures of the documents `open`, by uid.
pub(crate) fn retain_open(ctx: &egui::Context, open: &[u64]) {
    Thumbnails::<MaskKey>::in_context(ctx, "vc-mask-thumbs", ThumbnailOptions::new()).retain(ctx, |key| open.contains(&key.uid));
}

/// The mask row's pictures, rendered as jobs so a drag never waits for them.
pub(crate) struct MaskThumbs<'a> {
    doc: &'a Arc<Document>,
    revision: u64,
    /// The stroke trimming cache key, whose low bit is the render setting.
    trim: u64,
    /// What the pictures show besides the document ([`super::picture_key`]).
    pictures: u64,
}

impl<'a> MaskThumbs<'a> {
    /// The pictures of `doc` at `revision`, as they are drawn now.
    fn new(doc: &'a Arc<Document>, revision: u64) -> Self {
        Self { doc, revision, trim: trim_key(), pictures: super::picture_key() }
    }
}

thread_local! {
    static RENDERER: vectorcraft_render::KeptRenderer = vectorcraft_render::KeptRenderer::new();
}

/// The picture of `obj` (without its mask) or of its mask's art, `px` on a side, drawn with `opts`
/// ([`super::layers::thumb_options`]); `None` when there is nothing to draw.
fn thumb_image(
    doc: &Arc<Document>,
    obj: &Node,
    own_mask: bool,
    px: u32,
    bg: Option<[u8; 4]>,
    opts: &vectorcraft_render::RenderOptions,
) -> Option<egui::ColorImage> {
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
    let img = RENDERER.with(|r| r.borrow_mut().render_node_thumbnail_words_with(doc, n, px.max(8), bg, opts))?;
    Some(crate::canvas::color_image_owned(img))
}

impl ThumbSource<MaskKey> for MaskThumbs<'_> {
    fn revision(&self, key: &MaskKey, _: &ThumbRequest) -> Revision {
        Revision::of(&(self.revision, key.node, key.bg, key.own_mask, self.trim, self.pictures))
    }

    fn render(&self, key: &MaskKey, request: &ThumbRequest) -> ThumbRender {
        let Some(obj) = super::layers::node_arc(self.doc, key.node) else { return ThumbRender::Blank };
        let (doc, px, bg, own_mask) = (self.doc.clone(), request.side, key.bg, key.own_mask);
        let trim = self.trim & 1 != 0;
        // The job shows colors and pure black as they were when the picture was asked for.
        let (opts, cms) = (super::layers::thumb_options(), vectorcraft_color::cms::active());
        let job: ThumbJob = Box::new(move |_| {
            let draw = || thumb_image(&doc, &obj, own_mask, px, bg, &opts);
            let img = vectorcraft_color::cms::with_active(cms, || with_trim_inner_lobes(trim, draw));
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
    let source = MaskThumbs::new(&st.doc, st.revision);
    let source = crate::ink_retry::InkRetry::new(ui.ctx(), "vc-mask-thumbs", &source);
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
    let out = List::<()>::new(tl!("Opacity mask thumbnails")).select(SelectMode::None).natural_height(true).enabled(object).show_items(
        ui,
        &keyed(&keys, |_| ()),
        &mut |_, _| row(),
    );
    crate::graphics::note_drawing(ui.ctx(), out.response.id);
    out.events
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

/// The check box of an option of the edited objects, mixed while they differ (`None`). Returns what a click sets: on
/// for a mixed box.
fn option_box(ui: &mut Ui, label: &'static str, on: Option<bool>, enabled: bool) -> Option<bool> {
    let on = on.map_or(Mixed::Mixed, Mixed::Same);
    Checkbox::new(Bind::given(on)).label(label).enabled(enabled).show(ui).events.committed().copied()
}

/// The Transparency panel: blend mode and opacity of the selection, or of the Appearance panel's active fill/stroke (whose object-only controls are greyed out), the opacity mask and the knockout options.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    // While editing a mask the panel shows the masked object (the selection is its mask art).
    let editing = app.session.active().is_some_and(|d| d.doc.mask_edit.is_some());
    let (info, n) = state(app);
    let has = n.is_some();
    let object = object_controls(app, editing);
    let Shown { opacity, blend, editable } = shown(app);
    let (mut shown_blend, blend_before) = (blend.map_or(Mixed::Mixed, Mixed::Same), blend.map_or(Mixed::Mixed, Mixed::Same));
    let entries = blend_entries();
    let target = super::transparency_target(app);
    let mut opacity_edit = None;
    Row::new().fill_width().show(ui, |ui, _| {
        Select::new(tl!("Blend Mode"), Bind::bound_mixed(&mut shown_blend).policy(EditPolicy::OnCommit), &entries)
            .sizing(Sizing::FillWidth)
            .enabled(editable)
            .show(ui);
        opacity_edit = Field::new(tl!("Opacity"))
            .sizing(Sizing::Content)
            .show(ui, |ui, _| {
                NumberField::new(tl!("Opacity"), Bind::given(opacity))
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
    if let Some(edit) = opacity_edit {
        apply_opacity(app, &edit, has);
    }
    Divider::horizontal().show(ui);

    let mask = n.as_deref().and_then(|n| n.extras().mask.as_deref());
    // The options of every mask that the two boxes edit, of which the first object can have none. Without any mask, the
    // options that a new one starts with.
    let (new_clip, new_invert) = app.session.new_mask_defaults();
    let (clip, invert) = if info.has_mask { (info.clip, info.invert) } else { (Some(new_clip), Some(new_invert)) };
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
            // Release takes the mask off each of the objects that has one.
            let label = if info.has_mask { tl!("Release") } else { tl!("Make Mask") };
            let enabled = object && (info.has_mask || can_make);
            let button = Button::new(label).enabled(enabled).tooltip(tl!("Select the art (and, on top of it, the mask object)")).show(ui);
            if button.clicked() {
                cmds.push((if info.has_mask { "transparency.releaseOpacityMask" } else { "transparency.makeOpacityMask" }, json!({})));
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
            let with_mask = object && info.has_mask;
            cmds.extend(option_box(ui, tl!("Clip"), clip, with_mask).map(|on| ("transparency.setOpacityMask", json!({"clip": on}))));
            cmds.extend(option_box(ui, tl!("Invert Mask"), invert, with_mask).map(|on| ("transparency.setOpacityMask", json!({"invert": on}))));
        });
    });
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
        // With nothing selected the options are off.
        let (isolate, knockout_shape) = if has { (info.isolate, info.knockout_shape) } else { (Some(false), Some(false)) };
        // Neutral (and mixed) show a dash; a click moves on → neutral → off → on (mixed → on).
        let mut group = match info.knockout {
            Some(Knockout::On) => Mixed::Same(true),
            Some(Knockout::Off) => Mixed::Same(false),
            _ => Mixed::Mixed,
        };
        let group_before = group;
        cmds.extend(option_box(ui, tl!("Isolate Blending"), isolate, enabled).map(|on| ("transparency.set", json!({"isolate": on}))));
        Checkbox::new(Bind::bound_mixed(&mut group)).label(tl!("Knockout Group")).enabled(enabled).show(ui);
        if group != group_before {
            cmds.push(("transparency.set", json!({"knockout": info.knockout.map_or(Knockout::On, Knockout::cycle).label()})));
        }
        let shape = option_box(ui, tl!("Opacity & Mask Define Knockout Shape"), knockout_shape, enabled);
        cmds.extend(shape.map(|on| ("transparency.set", json!({"knockoutShape": on}))));
    }
    if !has && selection_len(app) == 0 {
        Text::new(tl!("No Selection")).shade(Shade::Muted).show(ui);
    }
    for (id, params) in cmds {
        app.run(id, params).ok();
    }
}

/// The menu's opacity-mask rows (label, command, enabled) for the objects of `info`; `can_make` enables Make
/// ([`menu_context`]). The others act on every mask of the objects: they turn the masks on or link them once all of them
/// are off or unlinked.
fn mask_items(info: &TransparencyInfo, can_make: bool) -> [(&'static str, &'static str, bool); 4] {
    [
        (tl!("Make Opacity Mask"), "transparency.makeOpacityMask", can_make),
        (tl!("Release Opacity Mask"), "transparency.releaseOpacityMask", info.has_mask),
        if info.disabled == Some(true) {
            (tl!("Enable Opacity Mask"), "transparency.enableOpacityMask", true)
        } else {
            (tl!("Disable Opacity Mask"), "transparency.disableOpacityMask", info.has_mask)
        },
        if info.linked == Some(false) {
            (tl!("Link Opacity Mask"), "transparency.linkOpacityMask", true)
        } else {
            (tl!("Unlink Opacity Mask"), "transparency.unlinkOpacityMask", info.has_mask)
        },
    ]
}

/// The values of the selected objects or, while a mask is edited (the selection then is its art), of the masked
/// object, whether the object controls apply, and whether Make is possible outside mask editing, which its check decides.
fn menu_context(app: &VectorcraftApp) -> (TransparencyInfo, bool, bool) {
    let editing = app.session.active().is_some_and(|d| d.doc.mask_edit.is_some());
    let info = app.session.transparency_info();
    let can_make = !editing && crate::menus::enabled(app, "transparency.makeOpacityMask");
    (info, object_controls(app, editing), can_make)
}

/// The panel menu's rows: the two view toggles, the opacity-mask commands, the new-mask defaults and the page options.
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    let command = |id: &str| PanelRow::Command(CommandRef::new(id));
    let (info, _, can_make) = menu_context(app);
    let items = mask_items(&info, can_make);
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
    let (info, object, can_make) = menu_context(app);
    for (label, id, enabled) in mask_items(&info, can_make) {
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
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use vectorcraft_engine::Session;

    include!("../tests/support/panels/transparency/tests.rs");

    /// Closing a document drops its opacity mask picture and preserves the open document's picture.
    #[test]
    fn mask_pictures_stay_only_for_open_documents() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        let thumbs = Thumbnails::<MaskKey>::in_context(&ctx, "vc-mask-thumbs", ThumbnailOptions::new());
        let revision = Revision::of(&0);
        let mut picture = || {
            app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let rect = run_cmd(&mut app, "shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30}));
            let id = rect["id"].clone();
            run_cmd(&mut app, "transparency.makeOpacityMask", json!({"ids": [id]}));
            run_cmd(&mut app, "transparency.stopEditingOpacityMask", json!({}));
            let key = MaskKey { uid: app.session.active().unwrap().uid, node: NodeId(id.as_u64().unwrap()), bg: None, own_mask: true };
            let image = egui::ColorImage::filled([16, 16], egui::Color32::WHITE);
            let texture = thumbs.cache().put(&ctx, key.clone(), revision, image);
            (key, texture)
        };
        let (closed, _) = picture();
        let (open, kept) = picture();
        let shown = |key| thumbs.cache().state(&ctx, key, revision).shown();
        assert!(shown(&closed).is_some());
        app.tick(&ctx);
        app.session.execute("file.close", &json!({"index": 0})).unwrap();
        app.tick(&ctx);
        assert!(shown(&closed).is_none());
        assert_eq!(shown(&open), Some(kept));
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
        assert_eq!(mask_items(&menu_context(&app).0, false).map(|(_, _, on)| on), [false, true, true, true], "the member's mask");
    }

    /// The check of Make Opacity Mask decides whether the menu enables it: one masked object gets no second mask, of two
    /// objects the lower one must have no mask, and three can all have one. A masked path of a compound path stands for
    /// the compound path, which can get a mask of its own.
    #[test]
    fn the_menu_enables_make_when_its_check_passes() {
        let mut app = new_app();
        let rectangle = |app: &mut VectorcraftApp, x| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}));
        let below = rectangle(&mut app, 80)["id"].clone();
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
        run_cmd(&mut app, "select.none", json!({}));
        assert_eq!(asked(&app), (1, false), "nothing selected");
        let layer = app.session.active().unwrap().doc.layers[0].id.0;
        run_cmd(&mut app, "select.set", json!({"ids": [layer]}));
        assert_eq!(asked(&app), (1, false), "a selected layer that is not the target");
        run_cmd(&mut app, "select.set", json!({"ids": [masked]}));
        assert_eq!(asked(&app), (1, false), "a masked object: Make is dimmed by its check");
        run_cmd(&mut app, "select.set", json!({"ids": [plain]}));
        assert_eq!(asked(&app), (1, true), "an object without a mask: Make's check runs once");
        run_cmd(&mut app, "select.set", json!({"ids": [masked, below]}));
        assert_eq!(asked(&app), (1, true), "a masked object selected first: it becomes the mask of the one below it");
        run_cmd(&mut app, "select.set", json!({"ids": [plain, masked]}));
        assert_eq!(asked(&app), (1, false), "the object below has a mask: Make is dimmed by its check");

        let member = rectangle(&mut app, 120)["id"].clone();
        let other = rectangle(&mut app, 130)["id"].clone();
        run_cmd(&mut app, "select.set", json!({"ids": [member, other]}));
        run_cmd(&mut app, "object.compoundPath.make", json!({}));
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({"ids": [member]}));
        run_cmd(&mut app, "transparency.stopEditingOpacityMask", json!({}));
        run_cmd(&mut app, "select.set", json!({"ids": [member]}));
        let info = app.session.transparency_info();
        assert_eq!((info.has_mask, info.unmasked), (true, false));
        assert_eq!(asked(&app), (1, true), "a masked path of a compound path that has no mask");

        for (object, x) in [(&below, 82), (&plain, 52)] {
            let art = rectangle(&mut app, x)["id"].clone();
            run_cmd(&mut app, "transparency.makeOpacityMask", json!({"ids": [object, art]}));
        }
        run_cmd(&mut app, "select.set", json!({"ids": [below, masked]}));
        assert_eq!(asked(&app), (1, false), "two masked objects");
        run_cmd(&mut app, "select.set", json!({"ids": [below, masked, plain]}));
        assert!(!app.session.transparency_info().unmasked);
        assert_eq!(asked(&app), (1, true), "three masked objects: the two lower ones go into a group without a mask");
        run_cmd(&mut app, "transparency.makeOpacityMask", json!({}));
    }

    /// The mask commands of the menu and the panel's button go by every mask of the selection, in either order of the
    /// objects: a first object without a mask leaves them enabled, and Enable and Link show only once every mask is
    /// disabled and unlinked. Each command covers every masked object in one undo step.
    #[test]
    fn the_mask_commands_go_by_every_selected_object() {
        let mut app = new_app();
        let rectangle =
            |app: &mut VectorcraftApp, x: i32| run_cmd(app, "shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].clone();
        let plain = rectangle(&mut app, 0);
        let [a, b] = [25, 50].map(|x| {
            let (object, art) = (rectangle(&mut app, x), rectangle(&mut app, x + 2));
            run_cmd(&mut app, "transparency.makeOpacityMask", json!({"ids": [object, art]}));
            object
        });
        // The commands after Make that the menu shows, and whether each is enabled.
        let shown = |app: &VectorcraftApp| {
            let (info, _, can_make) = menu_context(app);
            let [_, rest @ ..] = mask_items(&info, can_make);
            rest.map(|(_, id, on)| (id.trim_start_matches("transparency.").to_string(), on))
        };
        let row = |release: bool, disable: &str, unlink: &str| {
            [("releaseOpacityMask".to_string(), release), (format!("{disable}OpacityMask"), release), (format!("{unlink}OpacityMask"), release)]
        };
        run_cmd(&mut app, "select.set", json!({"ids": [plain]}));
        assert_eq!(shown(&app), row(false, "disable", "unlink"), "no mask");
        run_cmd(&mut app, "transparency.disableOpacityMask", json!({"ids": [a]}));
        run_cmd(&mut app, "transparency.unlinkOpacityMask", json!({"ids": [a]}));
        for (ids, disable, unlink) in [
            (json!([plain, a]), "enable", "link"),
            (json!([a, plain]), "enable", "link"),
            (json!([plain, b]), "disable", "unlink"),
            (json!([a, b]), "disable", "unlink"),
            (json!([b, a]), "disable", "unlink"),
        ] {
            run_cmd(&mut app, "select.set", json!({ "ids": ids }));
            assert_eq!(shown(&app), row(true, disable, unlink), "{ids}");
        }

        run_cmd(&mut app, "select.set", json!({"ids": [plain, a, b]}));
        let undo = app.session.doc().unwrap().history.undo.len();
        let mut panel = Panel::new(app, show);
        assert!(panel.shows("Release") && !panel.shows("Make Mask"));
        panel.click("Release");
        let app = panel.app();
        let info = app.session.transparency_info();
        assert_eq!((info.has_mask, info.unmasked), (false, true));
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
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
        // The menu is enabled for the masked object while editing (Make is not).
        let items = mask_items(&info, false);
        assert_eq!((info.ids, n.as_ref().map(|n| n.id.0)), (vec![vectorcraft_doc::NodeId(a)], Some(a)));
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
        let opts = super::super::layers::thumb_options();
        let drawn = |n: &Node, own_mask| thumb_image(&doc, n, own_mask, 44, None, &opts);
        let without = drawn(&n, false).expect("the object draws");
        assert!(without == drawn(&bare, false).expect("the bare object draws"), "the object without its mask");
        assert!(without != drawn(&n, true).expect("the mask draws"), "the mask changes the drawing");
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

    /// The object's thumbnail shows pure CMYK black as the canvas does.
    #[test]
    fn the_object_thumbnail_follows_the_black_on_screen() {
        use crate::testing::black_on_screen;
        if !crate::testing::in_own_process("panels::transparency::tests::the_object_thumbnail_follows_the_black_on_screen") {
            return;
        }
        let doc = Arc::new(black_on_screen::page());
        let node = doc.layers[0].children().unwrap()[0].id;
        let (key, request) = (MaskKey { uid: 1, node, bg: None, own_mask: false }, ThumbRequest::for_cell(20.0, 1.0));
        black_on_screen::assert_followed(|| {
            let source = MaskThumbs::new(&doc, 1);
            (source.revision(&key, &request), source.render(&key, &request))
        });
    }

    /// The object's thumbnail shows its colors as in the color settings in force when it was asked for.
    #[test]
    fn the_object_thumbnail_keeps_its_color_settings() {
        crate::testing::black_on_screen::assert_colors_kept(|doc| {
            let node = doc.layers[0].children().unwrap()[0].id;
            MaskThumbs::new(doc, 1).render(&MaskKey { uid: 1, node, bg: None, own_mask: false }, &ThumbRequest::for_cell(20.0, 1.0))
        });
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
        let opts = super::super::layers::thumb_options();
        for own_mask in [false, true] {
            for bg in [None, Some([255; 4])] {
                crate::canvas::clear_handed_over();
                let image = thumb_image(&doc, &n, own_mask, 44, bg, &opts).expect("the thumbnail draws");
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

    /// Frame transparency needs a paint row; clearing or rejecting a row choice preserves the document.
    #[test]
    fn type_path_review_transparency_controls_require_a_frame_row() {
        let (app, id) = frame_selection_app();
        let mut panel = Panel::new(app, show);
        assert!(!panel.enabled_role("Opacity", Role::SPIN_BUTTON));
        assert!(!panel.enabled("Blend Mode"));
        assert!(!panel.enabled("Isolate Blending"));
        assert_eq!(shown(&mut panel.app()), Shown { opacity: None, blend: None, editable: false });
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
        let values = shown(&mut app);
        assert_eq!((values.opacity, values.editable), (Some(40.0), true));
        let info = app.session.transparency_info();
        assert!((info.opacity.unwrap() - 40.0).abs() < 1e-6);
    }
}
