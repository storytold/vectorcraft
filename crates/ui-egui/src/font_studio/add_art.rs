//! Type › Add Selection as Characters…: the selected art, or art dragged onto the Create Font window, becomes
//! characters of the font. The dialog shows each object in reading order with the character typed for it. OK files the
//! values, and [`pump`] runs `document.addSelectionAsCharacters` with them: the dialog closes once the characters are
//! added and shows the reason when they can't be.
//!
//! Fields: `characters` (one for each object), `art` (`move` or `copy`) and `scale` (percent, or `null` for the scale
//! that fits the glyph artboards).

use std::borrow::Cow;
use std::sync::Arc;

use craft::behavior::keyed;
use craft::ui::buttons::Button;
use craft::ui::choice::{Checkbox, Segmented};
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, announce};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::FormDialog;
use craft::ui::primitives::textures::{Priority, ThumbPaint, ThumbRequest};
use craft::ui::runtime::env::{Label, UnitKind};
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::sections::DropAction;
use craft::ui::text::{NumberField, TextField};
use craft::ui::tile_grid::{Tile, TileGrid};
use egui::{Context, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId};
use vectorcraft_engine::cmd::fontfromart::{ADD, ArtItem, SCALES, art_in_reading_order, check, typed_characters};
use vectorcraft_engine::font_export::{ARTBOARD_NAME_MAPPING_GUIDANCE, require_saved_artboard_name_mapping};

use crate::VectorcraftApp;
use crate::panel_drag::PanelDrag;
use crate::panels::layers::{NodeThumb, NodeThumbs, link_thumbnails};

/// The command that opens the dialog; the dialog's key.
pub(crate) const CMD: &str = "type.addSelectionAsCharacters";

/// The rows of tiles the dialog shows before they scroll.
const TILE_ROWS: u16 = 3;

/// What the dialog edits.
#[derive(Clone, Debug, Default, PartialEq)]
struct Values {
    characters: String,
    copy: bool,
    /// The scale of the art in percent; `None` fits it to the glyph artboards.
    scale: Option<f64>,
}

impl Values {
    fn art(&self) -> &'static str {
        if self.copy { "copy" } else { "move" }
    }
}

/// The font settings that place characters, as the Create Font window shows them. Its preview and export use them
/// before they are saved.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spacing {
    baseline: u16,
    margin: u16,
    auto_space: bool,
}

impl Spacing {
    /// The settings the window has for the drawing `uid`; `None` while it has none.
    fn shown(app: &VectorcraftApp, uid: u64) -> Option<Self> {
        let studio = app.ui.font_studio.as_ref().filter(|studio| studio.uid == Some(uid))?;
        Some(Self { baseline: studio.baseline.unwrap_or(800), margin: studio.margin, auto_space: studio.auto_space })
    }
}

/// What OK does: the values, and the drawing and objects they are for.
#[derive(Clone, Debug, PartialEq)]
struct Request {
    values: Values,
    /// The drawing the dialog was opened on: its uid and how many times it was reverted.
    drawing: (u64, u64),
    ids: Vec<NodeId>,
}

impl Request {
    /// The params of `document.addSelectionAsCharacters`; without `spacing` the command uses the saved font settings.
    fn params(&self, spacing: Option<Spacing>) -> Value {
        let ids: Vec<u64> = self.ids.iter().map(|id| id.0).collect();
        let mut params = json!({"characters": self.values.characters, "ids": ids, "art": self.values.art()});
        if let Some(scale) = self.values.scale {
            params["scale"] = json!(scale);
        }
        if let Some(Spacing { baseline, margin, auto_space }) = spacing {
            params["baseline"] = json!(baseline);
            params["margin"] = json!(margin);
            params["autoSpace"] = json!(auto_space);
        }
        params
    }

    /// Refuses, in English, when the active drawing is not the one the dialog was opened on.
    fn check_drawing(&self, app: &VectorcraftApp) -> Result<(), String> {
        let here = app.session.active().is_some_and(|st| (st.uid, st.reverts) == self.drawing);
        if here { Ok(()) } else { Err("Add Selection as Characters works on the document it was opened on".to_owned()) }
    }
}

/// The answer of [`check`] to `values` on a revision of a drawing: the scale of the art, or why the art can't be
/// added, in English.
#[derive(Clone, Debug)]
struct Checked {
    /// The uid and the revision of the drawing in front; `None` with no drawing open.
    revision: Option<(u64, u64)>,
    spacing: Option<Spacing>,
    values: Values,
    answer: Result<f64, String>,
}

struct AddArtDialog {
    id: DialogId,
    values: Values,
    drawing: (u64, u64),
    /// The drawing as it was when the dialog opened, for the pictures of the art.
    doc: Arc<Document>,
    /// The art in reading order.
    items: Vec<ArtItem>,
    checked: Option<Checked>,
    /// What OK filed, until [`pump`] has answered it.
    held: HeldAnswer<Request>,
}

impl AddArtDialog {
    fn request(&self) -> Request {
        Request { values: self.values.clone(), drawing: self.drawing, ids: self.items.iter().map(|item| item.id).collect() }
    }

    /// The last check, when it was of the values shown.
    fn answer(&self) -> Option<&Result<f64, String>> {
        self.checked.as_ref().filter(|checked| checked.values == self.values).map(|checked| &checked.answer)
    }

    /// Why the art can't be added, in the interface language; `None` when it can, or while the values wait for their
    /// check.
    fn problem(&self) -> Option<String> {
        if typed_characters(&self.values.characters).is_empty() {
            return Some(tl!("Type a character for each object").to_owned());
        }
        self.answer()?.as_ref().err().map(|why| crate::i18n::reason(why))
    }

    /// Whether OK can be pressed: the values passed their check, and no earlier press waits for its answer.
    fn ready(&self) -> bool {
        !self.held.is_waiting() && self.answer().is_some_and(Result::is_ok)
    }

    /// Files OK for [`pump`], unless one waits or the values are known to be wrong.
    fn file(&mut self) {
        if !self.held.is_waiting() && self.problem().is_none() {
            self.held.file(self.request());
        }
    }
}

/// Opens the dialog for the objects `ids`, or for the selected ones.
pub(crate) fn open(app: &mut VectorcraftApp, ids: Option<&[NodeId]>) -> Result<Value, String> {
    let items = art_in_reading_order(&app.session, ids).map_err(|error| message(&error.to_string()))?;
    let st = app.session.active().ok_or(tl!("No document is open"))?;
    require_saved_artboard_name_mapping(&st.doc)?;
    if let Some(studio) = app.ui.font_studio.as_ref().filter(|studio| studio.uid == Some(st.uid)) {
        require_artboard_names(studio)?;
    }
    let dialog = AddArtDialog {
        id: dialog_id(CMD),
        values: Values::default(),
        drawing: (st.uid, st.reverts),
        doc: st.doc.clone(),
        items,
        checked: None,
        held: HeldAnswer::new(),
    };
    let dialogs = app.dialogs().ok_or(tl!("No window is open"))?;
    dialogs.with(|host| host.open(dialog));
    Ok(json!({"dialog": CMD}))
}

/// Refuses a window whose Characters field holds a sequence, saved or not: another artboard would leave it one
/// character short.
fn require_artboard_names(studio: &super::Studio) -> Result<(), &'static str> {
    if studio.sequence.is_empty() { Ok(()) } else { Err(ARTBOARD_NAME_MAPPING_GUIDANCE) }
}

/// The engine's message without the name of the command.
fn message(error: &str) -> String {
    error.strip_prefix(&format!("invalid parameters for `{ADD}`: ")).unwrap_or(error).to_owned()
}

/// The button of the Create Font window. → whether it was clicked.
pub(super) fn button(ui: &mut Ui, selected: bool) -> bool {
    let tip = tl!("Turn each selected object or group into a character. You can also drag art from the canvas onto this window.");
    Button::new(tl!("Add Selection as Characters…")).tooltip(tip).enabled(selected).show(ui).clicked()
}

/// Takes art of `drawing` dragged from the canvas onto the part of the window `ui` shows. → the objects dropped.
pub(super) fn dropped(ui: &mut Ui, drawing: (u64, u64)) -> Option<Vec<NodeId>> {
    let (uid, reverts) = drawing;
    let area = ui.max_rect().intersect(ui.clip_rect());
    let target = DropAction::<PanelDrag>::new(move |drag| drag.artwork_for(uid, reverts).is_some()).id_salt("create-font-art");
    let payload = target.show_at(ui, area, |_, _| {}).output.dropped?;
    payload.artwork_for(uid, reverts).map(<[NodeId]>::to_vec)
}

/// Opens the dialog when the button was clicked or art was dropped on the window, and shows in the window why it can't.
pub(super) fn asked(app: &mut VectorcraftApp, studio: &mut super::Studio, ctx: &Context, clicked: bool, dropped: Option<&[NodeId]>) {
    if !clicked && dropped.is_none() {
        return;
    }
    studio.error.clear();
    studio.outline_error = None;
    // The window's settings are in `studio` and not in `app` while it shows.
    if let Err(error) = require_artboard_names(studio).map_err(str::to_owned).and_then(|()| open(app, dropped)) {
        studio.fail(error);
    }
    ctx.request_repaint();
}

/// The art in reading order, each object over the character it becomes.
fn tiles(ui: &mut Ui, uid: u64, doc: &Arc<Document>, items: &[ArtItem], characters: &[char]) {
    let source = keyed(items, |item: &ArtItem| item.id).with_text(|item| Cow::Borrowed(item.name.as_str()));
    let places: std::collections::HashMap<NodeId, usize> = items.iter().enumerate().map(|(place, item)| (item.id, place)).collect();
    let grid = TileGrid::new(tl!("Characters in order")).select(SelectMode::Single).max_rows(TILE_ROWS).show_items(ui, &source, &mut |id, _| {
        let Some((place, item)) = places.get(id).and_then(|place| Some((*place, items.get(*place)?))) else { return Tile::new(String::new()) };
        let label = characters.get(place).map_or_else(|| tl!("None").to_owned(), char::to_string);
        let number = (place + 1).to_string();
        let tip = crate::i18n::fmt(tl!("Object {n}: {name}"), &[("n", &number), ("name", &item.name)]);
        let (doc, node) = (doc.clone(), item.id);
        Tile::new(label).tooltip(tip).thumb(ThumbAspect::SQUARE, move |painter, rect| {
            let ctx = painter.painter.ctx();
            let store = link_thumbnails(ctx);
            let nodes = NodeThumbs::new(&doc, |id| doc.node_arc(id).cloned());
            let request = ThumbRequest::for_cell(rect.width().max(rect.height()), painter.pixels_per_point());
            let state = store.state(ctx, &nodes, &NodeThumb { uid, node }, &request, Priority::VISIBLE);
            store.paint(painter, rect, &state, &ThumbPaint::default());
        })
    });
    crate::graphics::note_drawing(ui.ctx(), grid.response.response.id);
}

/// The characters, what happens to the art, and its scale; `fitted` is the scale the check gave the art.
fn fields(ui: &mut Ui, values: &mut Values, objects: usize, fitted: Option<f64>) {
    let label = tl!("Characters");
    Field::new(label).show(ui, |ui, _| {
        TextField::new(label, Bind::bound(&mut values.characters)).limit(None).show(ui);
    });
    let (typed, count) = (typed_characters(&values.characters).len().to_string(), objects.to_string());
    Text::new(crate::i18n::fmt(tl!("{typed} of {count} characters"), &[("typed", &typed), ("count", &count)])).shade(Shade::Muted).show(ui);
    let label = tl!("Art");
    Field::new(label).show(ui, |ui, _| {
        let entries = [Entry::new(false, tl!("Move")), Entry::new(true, tl!("Copy"))];
        Segmented::new(label, Bind::bound(&mut values.copy), &entries).show(ui);
    });
    let label = tl!("Scale");
    Field::new(label).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let mut fits = values.scale.is_none();
            if Checkbox::new(Bind::bound(&mut fits)).label(tl!("Fit the glyph artboards")).show(ui).events.committed().is_some() {
                values.scale = (!fits).then(|| fitted.unwrap_or(100.));
            }
            let shown = values.scale.or(fitted);
            let field = NumberField::new(label, Bind::given(shown)).unit_kind(UnitKind::Percent).range(SCALES).enabled(values.scale.is_some());
            if let Some(scale) = field.show(ui).edit.events.landed().copied().flatten() {
                values.scale = Some(scale);
            }
        });
    });
}

impl StackDialog for AddArtDialog {
    type Result = ();

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(CMD)
    }

    /// A press of OK files the request for [`pump`]; the pass after the characters were added closes the dialog.
    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<()>> {
        // A measuring run closes nothing.
        let finish = self.held.is_accepted() && !craft::ui::runtime::measure::active(ui.ctx());
        let (ready, waiting) = (self.ready(), self.held.is_waiting());
        let refusal = self.held.refusal().filter(|(_, refused)| refused.values == self.values).map(|(reason, _)| reason.as_str().to_owned());
        let wrong = self.problem();
        let problem = wrong.clone().or(refusal);
        let fitted = self.answer().and_then(|answer| answer.as_ref().ok()).copied();
        let AddArtDialog { values, drawing, doc, items, .. } = self;
        let opened = values.clone();
        let mut form = FormDialog::new(tl!("Add Selection as Characters"), Bind::bound(values)).ok_label(tl!("Add"));
        form = form.accept_stays_open(true).ok_enabled(wrong.is_none() && !waiting);
        if let Some(reason) = wrong {
            form = form.ok_reason(reason);
        }
        let shown = form.show(ui, |ui, form, values| {
            Text::new(tl!("Type one character for each object, in the order shown. A group is one character.")).show(ui);
            tiles(ui, drawing.0, doc, items, &typed_characters(&values.characters));
            FieldGroup::new(tl!("Characters")).show(ui, |ui, _| fields(ui, values, items.len(), fitted));
            // Nothing typed yet is no mistake to point out.
            if let Some(reason) = problem.as_ref().filter(|_| !values.characters.is_empty()) {
                Text::new(reason.clone()).shade(Shade::Muted).show(ui);
            }
            if finish {
                form.request_close_as(CloseReason::Activated);
            }
            // The press that ends typing in a field, such as Enter in Scale, is OK too: `pump` checks what it filed.
            ready || (!waiting && *values != opened)
        });
        if shown.picked == Some(0) {
            self.file();
        }
        if finish && shown.closed == Some(CloseReason::Activated) {
            return Some(self.held.finish().map_or(DialogResult::Cancel, |_| DialogResult::Ok(())));
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }

    /// Files OK also for values that wait for their check: [`pump`] adds the characters or refuses the values.
    fn confirm(&mut self, _: &Context) -> Option<()> {
        if self.held.is_accepted() {
            return self.held.finish().map(|_| ());
        }
        self.file();
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn json_fields(&self) -> Option<Value> {
        Some(json!({"characters": self.values.characters, "art": self.values.art(), "scale": self.values.scale}))
    }

    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        let refused = || FieldRefusal::Rejects(&value).message(field);
        match field {
            "characters" => self.values.characters = value.as_str().ok_or_else(refused)?.to_owned(),
            "art" => {
                self.values.copy = match value.as_str() {
                    Some("move") => false,
                    Some("copy") => true,
                    _ => return Err(refused()),
                }
            }
            "scale" if value.is_null() => self.values.scale = None,
            "scale" => self.values.scale = Some(value.as_f64().filter(|scale| SCALES.contains(scale)).ok_or_else(refused)?),
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }

    crate::dialogs::batch::sets_all_or_none!(values);
}

/// What a check depends on besides the values: the uid and the revision of the drawing in front, and the settings the
/// Create Font window shows for it.
fn shown_state(app: &VectorcraftApp) -> (Option<(u64, u64)>, Option<Spacing>) {
    let revision = app.session.active().map(|st| (st.uid, st.revision));
    (revision, revision.and_then(|(uid, _)| Spacing::shown(app, uid)))
}

/// Checks the values of `request` on the drawing in front.
fn checked(app: &VectorcraftApp, request: &Request) -> Checked {
    let (revision, spacing) = shown_state(app);
    let answer = request.check_drawing(app).and_then(|()| check(&app.session, &request.params(spacing)).map_err(|error| message(&error.to_string())));
    Checked { revision, spacing, values: request.values.clone(), answer }
}

/// Adds the characters of a filed OK and answers it, and checks the values of an open dialog when they or the drawing
/// changed.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let filed = dialogs.with(|host| {
        // The result of a closed dialog holds nothing to do; drop it.
        let _ = host.take::<AddArtDialog>();
        host.get_mut_by_id::<AddArtDialog>(dialog_id(CMD)).and_then(|dialog| dialog.held.take())
    });
    if let Some(request) = filed {
        let outcome = add(app, &request).map_err(|error| message(&error));
        let said = outcome.as_ref().map_or_else(|reason| std::slice::from_ref(reason), Vec::as_slice);
        announce(ctx, crate::i18n::msg_sentences(said), Politeness::Polite);
        app.status_with_sentences(said.to_vec());
        // The reason shows until the values, the drawing or the spacing changes, which the next check finds from here. OK
        // stays on for a reason the check does not have, such as a script that runs.
        let checked = outcome.is_err().then(|| checked(app, &request));
        let answer = outcome.map(drop).map_err(|why| Label::from(app.refusal(dialog_id(CMD), why)));
        dialogs.with(|host| {
            if let Some(dialog) = host.get_mut_by_id::<AddArtDialog>(dialog_id(CMD)) {
                dialog.checked = checked.or(dialog.checked.take());
                dialog.held.answer(answer);
            }
        });
        // The dialog closes or shows the reason in the next pass.
        ctx.request_repaint();
        return;
    }
    let (revision, spacing) = shown_state(app);
    let waiting = dialogs.with(|host| {
        // The characters of an accepted OK are in the drawing already.
        let dialog = host.get_mut_by_id::<AddArtDialog>(dialog_id(CMD)).filter(|dialog| !dialog.held.is_waiting())?;
        let known = dialog
            .checked
            .as_ref()
            .is_some_and(|checked| checked.revision == revision && checked.spacing == spacing && checked.values == dialog.values);
        (!known && !typed_characters(&dialog.values.characters).is_empty()).then(|| dialog.request())
    });
    let Some(request) = waiting else { return };
    let checked = checked(app, &request);
    dialogs.with(|host| {
        if let Some(dialog) = host.get_mut_by_id::<AddArtDialog>(dialog_id(CMD)) {
            dialog.held.clear_refusal();
            dialog.checked = Some(checked);
        }
    });
    ctx.request_repaint();
}

/// Runs the command, goes to the first new artboard and returns the sentences that the status bar shows, in English.
fn add(app: &mut VectorcraftApp, request: &Request) -> Result<Vec<String>, String> {
    request.check_drawing(app)?;
    super::finish_edits_before_glyph_artboards(app, ADD)?;
    let made = app.run(ADD, request.params(Spacing::shown(app, request.drawing.0)))?;
    let characters = made["characters"].as_array().map(Vec::as_slice).unwrap_or_default();
    if let Some(index) = characters.first().and_then(|first| first["index"].as_u64()) {
        app.run("view.goToArtboard", json!({"index": index}))?;
        let board = usize::try_from(index).ok().and_then(|index| app.session.active()?.doc.artboards.get(index)).map(|board| board.id);
        if let Some(studio) = &mut app.ui.font_studio {
            studio.error.clear();
            studio.outline_error = None;
            studio.opened_glyph = board;
        }
    }
    let count = characters.len().to_string();
    let mut unfinished: Vec<&str> = made["issues"].as_array().into_iter().flatten().filter_map(|issue| issue["character"].as_str()).collect();
    unfinished.dedup();
    let warning = made["warning"].as_str();
    if unfinished.is_empty()
        && let Some(warning) = warning
    {
        return Ok(vec![crate::i18n::fmt(
            tl_later!("Characters added: {count}. They could not be checked: {reason}"),
            &[("count", &count), ("reason", warning)],
        )]);
    }
    if unfinished.is_empty() {
        return Ok(vec![crate::i18n::fmt(tl_later!("Characters added: {count}"), &[("count", &count)])]);
    }
    let unfinished = unfinished.join(" ");
    let said = tl_later!("Characters added: {count}. Check their outlines before you export: {characters}");
    let said = crate::i18n::fmt(said, &[("count", &count), ("characters", &unfinished)]);
    // Characters with issues were checked, though an error in the font settings can keep a part of the check from running.
    Ok(std::iter::once(said).chain(warning.map(str::to_owned)).collect())
}

#[cfg(test)]
mod tests;
