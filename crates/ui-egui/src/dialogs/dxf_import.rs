//! DXF Import Options: opening or placing a DXF or DWG drawing asks which layout to import (model space
//! or a paper layout, previewed), its scale (fitted to the artboard, or 1 unit of the art = N
//! drawing units: by default the drawing at 1:1 in its own unit), whether lineweights scale with
//! it, whether it is centred, and whether its layers merge into one. Its external references are
//! listed with the file found for each; Locate… picks the drawing for one that isn't found.
//!
//! Fields: `mode` (`open` | `place`), `layouts` (model space first), `units` and `version` (what
//! the drawing declares), `xrefs` (`[{name, path, found, checked}]`; `checked` tells whether the
//! file was looked for or the reference names none), `previewed` (whether the preview shows the
//! current choices), `previewError` (why they can't be imported or previewed, including when the
//! job ends without a result, or `null`), and the `dxf` options of `document.open`: `layout`, `fit`,
//! `unit` (a unit name), `scale`, `scaleLineweights`, `center`,
//! `mergeLayers`, `xrefPaths` (`{name: path}`, the files located). The file, its name and path
//! and the other `file.place` params stay with the dialog's OK, which opens or places the drawing
//! and remembers the fit, lineweight, centring and layer choices for the next one; errors keep
//! the dialog open.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use craft::behavior::ColumnWidth;
use craft::host::{PickKind, PickRequest};
use craft::theme::TypeRole;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Show as _, ShowContainer as _, announce};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, HeldAnswer, HeldOk, HoldsOk, StackDialog, dialog_id};
use craft::ui::display::{Elide, Picture, PictureSize, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::ThumbSize;
use craft::ui::pickers::Select;
use craft::ui::primitives::textures::Revision;
use craft::ui::runtime::env::Label;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::text::NumberField;
use craft_geom::{Point, Rect, Size, Vec2};
use egui::{Color32, ColorImage, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_doc::cancel::{self, CancelToken};
use vectorcraft_doc::source::Source as FileSource;
use vectorcraft_engine::cmd::fileio::{self, FileBytes, OpenFile};
use vectorcraft_ui_dialogs::drawing_options::{read_scale_unit, scale_range, scale_units};

use super::host::open_held;
use super::import_opens::Held;
use super::import_pdf::{PlaceSource, next_token, other_place_params, place_source, preview_scale, render_preview, with_file};
use super::missing_links::Asked;
use super::set_rules::number_in;
use crate::placing::{MAX_HELD, ReadOrigin};
use crate::{VectorcraftApp, file_asks, io};

pub const KIND: &str = "dxfImport";

/// The preview, and the choices beside it or, in a narrow window, under it.
const BESIDE: [ColumnWidth; 2] = [ColumnWidth::Content; 2];

/// How often the dialog looks for the answer of a Locate… picker.
const POLL: Duration = Duration::from_millis(100);

/// How bright the preview is beside the artboard, against on it.
const OFF_ARTBOARD_FACTOR: f32 = 0.8;

/// The choices the next drawing starts from (the scale belongs to each drawing's units).
const REMEMBERED: [&str; 4] = ["fit", "scaleLineweights", "center", "mergeLayers"];

/// What DXF Import Options answers with.
#[derive(Clone, PartialEq)]
pub struct DxfChoices {
    /// The layout to import: `Model` or a paper layout's name.
    pub layout: String,
    /// Scale to Fit Artboard.
    pub fit: bool,
    /// The unit of the art in `1 unit = scale drawing units`.
    pub unit: Unit,
    /// The drawing units one unit of the art stands for.
    pub scale: f64,
    /// Whether lineweights scale with the drawing.
    pub scale_lineweights: bool,
    /// Whether the art is centred.
    pub center: bool,
    /// Whether the layers merge into one.
    pub merge_layers: bool,
    /// The drawing located for each external reference not found, by the reference's name.
    pub xref_paths: Vec<(String, String)>,
}

impl Default for DxfChoices {
    fn default() -> Self {
        DxfChoices {
            layout: "Model".into(),
            fit: false,
            unit: Unit::Millimeters,
            scale: 1.0,
            scale_lineweights: false,
            center: true,
            merge_layers: false,
            xref_paths: vec![],
        }
    }
}

impl DxfChoices {
    /// The drawing located for external reference `name`.
    fn located(&self, name: &str) -> Option<&str> {
        self.xref_paths.iter().find(|(n, _)| n == name).map(|(_, p)| p.as_str())
    }

    /// Read external reference `name` from `path`.
    fn locate(&mut self, name: &str, path: String) {
        self.xref_paths.retain(|(n, _)| n != name);
        self.xref_paths.push((name.to_string(), path));
    }
}

/// An external reference of the drawing: its name, the path it names, and the file found for it.
#[derive(Clone, Debug, PartialEq)]
struct XrefRow {
    name: String,
    path: String,
    found: Option<String>,
    /// Whether the file at `path` was looked for when the dialog opened or the row was added. The
    /// dialog looks for the first [`vectorcraft_cad::MAX_XREF_LOOKUPS`] as it opens and leaves the rest
    /// to the preview.
    looked_for: bool,
}

impl XrefRow {
    /// Whether the current preview looked for the file, or the dialog did before a preview read it.
    fn checked(&self, located: Option<&str>, read: Option<&PreviewReads>) -> bool {
        match read {
            _ if located.is_none() && self.path.is_empty() => true,
            Some(read) => read.checked.contains(&self.name.to_uppercase()),
            None => self.looked_for && located.is_none(),
        }
    }
}

/// What a preview did with the drawing's external references.
#[derive(Debug)]
struct PreviewReads {
    /// Each reference whose drawing it read, with the file read.
    files: Vec<(String, String)>,
    /// The references it looked for, by upper-case name.
    checked: HashSet<String>,
}

/// The drawing the dialog asks about.
struct Drawing {
    file: Held,
    /// Unique per drawing the dialog opened (keys its preview).
    token: u64,
    /// What the file was when it was read, for a drawing being placed.
    origin: ReadOrigin,
}

impl Drawing {
    /// `file` read from `origin`, with a token of its own.
    fn new(file: Held, origin: ReadOrigin) -> Arc<Self> {
        Arc::new(Self { file, token: next_token(), origin })
    }
}

/// Cancels the import of a preview that nothing waits for any more.
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// What the dialog's OK needs besides its choices.
struct Source {
    /// The `file.place` params the drawing is placed with; `None` opens it.
    place: Option<Value>,
    name: String,
    path: Option<String>,
    file: Arc<Drawing>,
    /// What a drawing read off the UI thread before its dialog opened brings.
    converted: Option<Converted>,
}

/// A drawing read off the UI thread before its dialog opened ([`converted`]).
pub(crate) struct Converted {
    /// The conversion of a DWG drawing, kept while the dialog is open, and for a place until the place's
    /// read is done ([`crate::placing::Placing::keep_next`]), so that its previews, its OK and that read
    /// read the drawing without converting it again.
    held: Option<vectorcraft_cad::dwg::Held>,
    /// Where it is placed, taken when Place started; `None` when it opens.
    placement: Option<crate::opening::Placement>,
    /// Continue in Background was used while it was read, so the read that OK starts shows no progress window.
    hidden: bool,
}

/// The drawing a preview imported, or why it can't be imported.
type PreviewImport = Result<fileio::dxfimport::PreviewDrawing, String>;

/// Wakes the dialog when a preview job finishes or is dropped.
struct PreviewReply {
    sender: Option<mpsc::Sender<PreviewImport>>,
    ctx: egui::Context,
}

impl PreviewReply {
    fn send(self, result: PreviewImport) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(result);
        }
    }
}

impl Drop for PreviewReply {
    fn drop(&mut self) {
        drop(self.sender.take());
        self.ctx.request_repaint();
    }
}

/// The DXF Import Options dialog: the layout preview and what the drawing declares on the left, the
/// choices on the right. OK files the choices for the app, which imports and answers; an error stays
/// under the choices until one changes.
pub struct DxfImportDialog {
    id: DialogId,
    /// The `file.place` params the drawing is placed with; `None` opens it.
    place: Option<Value>,
    /// The destination artboard's size and the placement center relative to its top-left corner.
    board: Option<(Size, Vec2)>,
    file: Arc<Drawing>,
    layouts: Vec<String>,
    units: String,
    version: String,
    choices: DxfChoices,
    opening: DxfChoices,
    /// The picture the pump rendered last, with the revision of the choices it shows ([`Self::revision`]).
    preview: Option<(Revision, Arc<ColorImage>)>,
    /// Why OK refuses the choices of the preview: a scale it shows fitted, or a drawing that can't be
    /// imported, whose preview is empty.
    preview_refused: Option<String>,
    /// The preview being imported off the UI thread, with the revision of its choices.
    pending_preview: Option<(Revision, std::sync::mpsc::Receiver<PreviewImport>, CancelOnDrop)>,
    /// The imports of previews whose choices changed while they ran, canceled and left to end ([`pump`]).
    stale_previews: Vec<std::sync::mpsc::Receiver<PreviewImport>>,
    /// Referenced DWG conversions kept until this preview is replaced or the dialog closes.
    xref_held: Vec<vectorcraft_cad::dwg::Held>,
    held: HeldAnswer<DxfChoices>,
    /// The drawing's path, which its external references are found from.
    path: Option<String>,
    /// Its external references.
    xrefs: Vec<XrefRow>,
    /// The picker locating an external reference (its index in `xrefs`).
    asked: Asked<usize>,
    /// Whether Locate… can ask for a file.
    can_pick: bool,
    /// The file access scope the dialog was opened in: its previews read references in it.
    scope: vectorcraft_engine::file_access::ScopeHandle,
    /// The references the shown preview read, and the revision of the layout and located files it read
    /// them for ([`Self::reads_revision`]).
    read: Option<(Revision, Arc<PreviewReads>)>,
    /// The choices of the OK that waits: they stay as filed until the app answers it, so the import
    /// uses the choices the dialog shows and the preview it keeps conversions from is theirs.
    filed: Option<DxfChoices>,
}

impl DxfImportDialog {
    /// The dialog for `file`'s `info`, starting from `choices`; the drawing is at `path`, if it has
    /// one, and Locate… shows when `can_pick`. `place` is the `file.place` params to place it with,
    /// or `None` to open it.
    fn new(
        place: Option<Value>,
        file: Arc<Drawing>,
        info: &vectorcraft_cad::DxfInfo,
        choices: DxfChoices,
        path: Option<String>,
        can_pick: bool,
    ) -> Self {
        let text = |v: Value| match v {
            Value::String(s) => s,
            other => other.to_string(),
        };
        // The UI thread looks for a limited number of files; the preview finds the rest.
        let xrefs = info
            .xrefs
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let looks = i < vectorcraft_cad::MAX_XREF_LOOKUPS && !x.path.is_empty();
                XrefRow {
                    name: x.name.clone(),
                    path: x.path.clone(),
                    found: looks.then(|| fileio::dxfimport::find_xref(&x.path, path.as_deref())).flatten(),
                    // There is no file to look for where the reference names none.
                    looked_for: looks || x.path.is_empty(),
                }
            })
            .collect();
        DxfImportDialog {
            id: dialog_id(KIND),
            path,
            xrefs,
            asked: Asked::default(),
            can_pick,
            scope: vectorcraft_engine::file_access::ScopeHandle::capture(),
            read: None,
            filed: None,
            place,
            board: None,
            file,
            layouts: info.layouts.clone(),
            units: text(json!(info.units)),
            version: text(json!(info.version)),
            opening: choices.clone(),
            choices,
            preview: None,
            preview_refused: None,
            pending_preview: None,
            stale_previews: Vec::new(),
            xref_held: Vec::new(),
            held: HeldAnswer::new(),
        }
    }

    /// The revision of the current choices while their picture has not been handed over ([`set_preview`](Self::set_preview)).
    pub fn wanted_preview(&self) -> Option<Revision> {
        let wanted = self.revision();
        self.preview.as_ref().is_none_or(|(shown, _)| *shown != wanted).then_some(wanted)
    }

    /// Why OK refuses the scale of the current choices, once their preview has found that it does.
    fn shown_refusal(&self) -> Option<String> {
        self.preview_refused.clone().filter(|_| self.wanted_preview().is_none())
    }

    /// The revision of the preview of the current choices.
    fn revision(&self) -> Revision {
        let board = self.board.map(|(size, at)| {
            let point = (!self.choices.fit && self.choices.center && !self.has_placement_target()).then_some([at.x.to_bits(), at.y.to_bits()]);
            ([size.width.to_bits(), size.height.to_bits()], point)
        });
        // Refresh the recorded references when their read key changes.
        Revision::of(&(self.reads_revision(), options(&self.choices).to_string(), board))
    }

    fn has_placement_target(&self) -> bool {
        self.place
            .as_ref()
            .is_some_and(|place| place.get("rect").is_some_and(|r| !r.is_null()) || place.get("replace").and_then(Value::as_bool) == Some(true))
    }

    /// The artwork and its artboard in the drawing's coordinates. A placement rectangle or
    /// replaced object shows only the artwork.
    fn shown_part(&self, doc: &vectorcraft_doc::Document, fitted: bool) -> Option<(Rect, Option<Rect>)> {
        let own = doc.artboards.first()?.rect;
        let art = vectorcraft_render::encode::art_bounds(doc).unwrap_or(own);
        if self.place.is_none() {
            return Some((own.union(art), Some(own)));
        }
        let target = self.board.filter(|_| !self.has_placement_target()).map(|(size, at)| {
            if fitted || !self.choices.center {
                Rect::new(own.x0, own.y1 - size.height, own.x0 + size.width, own.y1)
            } else {
                let natural = vectorcraft_engine::cmd::place::drawing_place_bounds(doc).unwrap_or(art);
                Rect::from_origin_size(natural.center() - at, size)
            }
        });
        Some((target.map_or(art, |t| t.union(art)), target))
    }

    /// The revision of the layout and located files that a preview's `read` references are kept for.
    fn reads_revision(&self) -> Revision {
        Revision::of(&(&self.choices.layout, &self.choices.xref_paths))
    }

    /// Returns the references read by the last preview of the current layout and located files.
    /// It returns `None` if no such preview has run or if the last one failed.
    fn read_now(&self) -> Option<&Arc<PreviewReads>> {
        self.read.as_ref().filter(|(key, _)| *key == self.reads_revision()).map(|(_, read)| read)
    }

    /// File the choices for the app to judge, keeping the layout and located references they
    /// preview until it answers.
    fn file_ok(&mut self) {
        self.filed = Some(self.choices.clone());
        self.held.file(self.choices.clone());
    }

    /// How many canceled previews still run. The results of those that ended are dropped.
    fn stale_running(&mut self) -> usize {
        self.stale_previews.retain(|stale| matches!(stale.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        self.stale_previews.len()
    }

    /// Cancels the running preview when it isn't one of the choices `wanted`, and leaves it to end.
    fn cancel_unwanted(&mut self, wanted: Option<Revision>) {
        if self.pending_preview.as_ref().is_some_and(|(key, ..)| Some(*key) != wanted) {
            self.stale_previews.extend(self.pending_preview.take().map(|(_, pending, _)| pending));
        }
    }

    /// Read the reference a Locate… picker asked for from the drawing it gave, once it answered.
    fn take_located(&mut self, ctx: &egui::Context) {
        if let Some((picked, row)) = self.asked.answer(ctx)
            && let (Some(path), Some(x)) = (picked.first_path(), self.xrefs.get(row))
        {
            self.choices.locate(&x.name, path.to_string_lossy().into_owned());
        }
    }

    /// Hands over the picture of the choices whose revision is `key`.
    pub fn set_preview(&mut self, key: Revision, image: Arc<ColorImage>) {
        self.preview = Some((key, image));
    }

    /// Keep missing nested references available to Locate, and note which references the preview
    /// of the current choices read, with the files it read. A preview that failed (`None`)
    /// drops what an earlier one read, so [`shown_file`] goes by the files looked for at the start.
    fn add_missing_xrefs(&mut self, imported: Option<&vectorcraft_cad::Imported>) {
        let Some(imported) = imported else {
            self.read = None;
            return;
        };
        let read =
            PreviewReads { files: imported.read_xrefs.clone(), checked: imported.checked_xrefs.iter().map(|name| name.to_uppercase()).collect() };
        let mut rows: HashMap<_, _> = self.xrefs.iter().enumerate().map(|(i, row)| (row.name.clone(), i)).collect();
        for x in &imported.missing_xrefs {
            let index = *rows.entry(x.name.clone()).or_insert(self.xrefs.len());
            let row = self.xrefs.get_mut(index);
            if row.as_ref().is_some_and(|row| row.path == x.path) {
                continue;
            }
            let looked_for = x.path.is_empty() || (read.checked.contains(&x.name.to_uppercase()) && self.choices.located(&x.name).is_none());
            let updated = XrefRow { name: x.name.clone(), path: x.path.clone(), found: None, looked_for };
            if let Some(row) = row {
                *row = updated;
            } else {
                self.xrefs.push(updated);
            }
        }
        self.read = Some((self.reads_revision(), Arc::new(read)));
    }
}

impl StackDialog for DxfImportDialog {
    type Result = DxfChoices;

    fn id(&self) -> DialogId {
        self.id
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<DxfChoices>> {
        // The app accepted the held OK: this pass closes the dialog with it. A measuring run closes nothing.
        let finish = self.held.is_accepted() && !craft::ui::runtime::measure::active(ui.ctx());
        let refusal = self.held.refusal().map(|(reason, refused)| (reason.clone(), refused.clone()));
        let ctx = ui.ctx().clone();
        let waiting = self.held.is_waiting();
        if !waiting {
            self.filed = None;
        }
        // A file located while OK waits is taken once the app has answered it.
        if !waiting {
            self.take_located(&ctx);
        }
        // A located file changes the choices, so the preview is compared with them after it is taken.
        let previewed = self.wanted_preview().is_none();
        let preview_refused = self.shown_refusal();
        let locating = self.asked.pending();
        if locating {
            ctx.request_repaint_after(POLL);
        }
        let read = self.read_now().cloned();
        let (xrefs, can_pick, mut locate) = (&self.xrefs, self.can_pick && !locating && !waiting, None);
        let title = if self.place.is_some() { tl!("Place DXF") } else { tl!("DXF Import Options") };
        let layouts: Vec<Entry<String>> = self.layouts.iter().map(|l| Entry::new(l.clone(), l.clone())).collect();
        let units: Vec<Entry<Unit>> = scale_units().map(|u| Entry::new(u, tl!(u.label()))).collect();
        let (revision, image) = match &self.preview {
            Some((revision, image)) => (*revision, Some(image.clone())),
            None => (Revision::default(), None),
        };
        let picture = || image.as_ref().map_or_else(|| ColorImage::filled([1, 1], Color32::TRANSPARENT), |i| ColorImage::clone(i));
        let declared = format!("DXF {} · {}", self.version, tl!(&self.units));
        let (token, scale_range) = (self.file.token, *vectorcraft_cad::SCALE_RANGE.start()..=*vectorcraft_cad::SCALE_RANGE.end());
        let shown = craft::ui::patterns::form_dialogs::FormDialog::new(title, Bind::bound(&mut self.choices))
            .opening(self.opening.clone())
            .accept_stays_open(true)
            // OK waits for the drawing a Locate… picker gives.
            .ok_enabled(!waiting && !locating)
            .show(ui, |ui, form, c| {
                Grid::new(&BESIDE).cells(CellAlign::Top).show(ui, |ui, _| {
                    Stack::new().show(ui, |ui, _| {
                        Picture::new(tl!("Preview"), token, picture).revision(revision).extent(PictureSize::Thumb(ThumbSize::Large)).show(ui);
                        Text::new(declared.clone()).show(ui);
                    });
                    Stack::new().show(ui, |ui, _| {
                        Field::new(tl!("Layout")).show(ui, |ui, _| {
                            if let Some(layout) = Select::new(tl!("Layout"), Bind::given(c.layout.clone()), &layouts)
                                .enabled(!waiting)
                                .show(ui)
                                .events
                                .landed()
                                .cloned()
                            {
                                c.layout = layout;
                            }
                        });
                        FieldGroup::new(tl!("Scaling")).show(ui, |ui, _| {
                            if let Some(fit) = craft::ui::choice::Checkbox::new(Bind::given(c.fit))
                                .label(tl!("Scale to Fit Artboard"))
                                .enabled(!waiting)
                                .show(ui)
                                .value()
                                .copied()
                            {
                                c.fit = fit;
                            }
                            Field::new(tl!("Scale")).show(ui, |ui, _| {
                                Row::new().show(ui, |ui, _| {
                                    Text::new("1").show(ui);
                                    if let Some(unit) = Select::new(tl!("Unit"), Bind::given(c.unit), &units)
                                        .enabled(!c.fit && !waiting)
                                        .show(ui)
                                        .events
                                        .landed()
                                        .copied()
                                    {
                                        c.unit = unit;
                                    }
                                    Text::new("=").show(ui);
                                    let scale = NumberField::new(tl!("Scale"), Bind::given(Some(c.scale)))
                                        .range(scale_range.clone())
                                        .enabled(!c.fit && !waiting)
                                        .show(ui)
                                        .edit
                                        .events
                                        .landed()
                                        .copied()
                                        .flatten();
                                    if let Some(scale) = scale {
                                        c.scale = scale;
                                    }
                                    Text::new(tl!("Units")).show(ui);
                                });
                            });
                            if let Some(on) = craft::ui::choice::Checkbox::new(Bind::given(c.scale_lineweights))
                                .label(tl!("Scale Lineweights"))
                                .enabled(!waiting)
                                .show(ui)
                                .value()
                                .copied()
                            {
                                c.scale_lineweights = on;
                            }
                        });
                        FieldGroup::new(tl!("Options")).show(ui, |ui, _| {
                            if let Some(on) = craft::ui::choice::Checkbox::new(Bind::given(c.center))
                                .label(tl!("Center Artwork"))
                                .enabled(!waiting)
                                .show(ui)
                                .value()
                                .copied()
                            {
                                c.center = on;
                            }
                            if let Some(on) = craft::ui::choice::Checkbox::new(Bind::given(c.merge_layers))
                                .label(tl!("Merge Layers"))
                                .enabled(!waiting)
                                .show(ui)
                                .value()
                                .copied()
                            {
                                c.merge_layers = on;
                            }
                        });
                        if !xrefs.is_empty() {
                            FieldGroup::new(tl!("External References")).show(ui, |ui, _| {
                                for (i, x) in xrefs.iter().enumerate() {
                                    let located = c.located(&x.name);
                                    let file = shown_file(x, located, read.as_deref());
                                    let checked = x.checked(located, read.as_deref());
                                    let named = located.unwrap_or(&x.path).to_string();
                                    Stack::new().show(ui, |ui, _| {
                                        Text::new(x.name.clone()).role(TypeRole::BodyStrong).show(ui);
                                        match file {
                                            Some(file) => {
                                                Text::new(file.to_string()).shade(Shade::Muted).elide(Elide::Path).tooltip(file.to_string()).show(ui)
                                            }
                                            None if named.is_empty() => Text::new(tl!("Names no file")).show(ui),
                                            // The preview is still looking for it.
                                            None if !checked && !previewed => {
                                                Text::new(tl!("Searching…")).shade(Shade::Muted).tooltip(named.clone()).show(ui)
                                            }
                                            // The preview failed or left it out without looking: only the path is known.
                                            None if !checked => {
                                                Text::new(named.clone()).shade(Shade::Muted).elide(Elide::Path).tooltip(named.clone()).show(ui)
                                            }
                                            None => Text::new(crate::i18n::fmt(tl!("Not found: {path}"), &[("path", &named)]))
                                                .elide(Elide::Path)
                                                .tooltip(named.clone())
                                                .show(ui),
                                        };
                                        // The import never reads a reference whose name is past the limit.
                                        let readable = x.name.len() <= vectorcraft_cad::MAX_XREF_NAME;
                                        if can_pick && readable && Button::new(tl!("Locate…")).show(ui).clicked() {
                                            locate = Some(i);
                                        }
                                    });
                                }
                            });
                        }
                    });
                });
                if let Some((reason, _)) = refusal.as_ref().filter(|(_, refused)| refused == c) {
                    Text::new(reason.clone()).show(ui);
                } else if let Some(reason) = &preview_refused {
                    Text::new(crate::i18n::msg(reason)).show(ui);
                }
                if finish {
                    form.request_close_as(CloseReason::Activated);
                }
                true
            });
        // While OK waits, every choice stays as filed.
        if waiting && let Some(filed) = &self.filed {
            self.choices.clone_from(filed);
        }
        if self.held.refusal().is_some_and(|(_, refused)| *refused != self.choices) {
            self.held.clear_refusal();
        }
        if let Some(row) = locate {
            self.asked.file(&ctx, reference_request(vectorcraft_cad::dwg::DECODES), row);
        }
        if shown.closed.is_some() {
            self.asked.forget(&ctx);
        }
        // The pass reports a press only in the pass that took the input, so a second pass of the frame files nothing.
        if shown.picked == Some(0) && !self.held.is_waiting() && !self.asked.pending() {
            self.file_ok();
        }
        if finish && shown.closed == Some(CloseReason::Activated) {
            return Some(self.held.finish().map_or(DialogResult::Cancel, DialogResult::Ok));
        }
        shown.closed.map(|_| DialogResult::Cancel)
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    /// OK as the button: files the choices and answers none, and answers the held choices once the app
    /// accepted them. A drawing a Locate… picker gave is taken first; while the picker is open, OK
    /// files nothing.
    fn confirm(&mut self, ctx: &egui::Context) -> Option<DxfChoices> {
        if self.held.is_accepted() {
            return self.held.finish();
        }
        if self.held.is_waiting() {
            return None;
        }
        self.take_located(ctx);
        if self.asked.pending() {
            return None;
        }
        self.file_ok();
        None
    }

    fn held_state(&self) -> Option<HeldOk> {
        self.held.state()
    }

    fn cancelled(&mut self, ctx: &egui::Context) {
        self.asked.forget(ctx);
    }

    fn json_fields(&self) -> Option<Value> {
        let c = &self.choices;
        // Each reference shows the file the dialog shows for it.
        let read = self.read_now().map(Arc::as_ref);
        let xrefs: Vec<Value> = self
            .xrefs
            .iter()
            .map(|x| {
                let located = c.located(&x.name);
                json!({"name": x.name, "path": x.path, "found": shown_file(x, located, read), "checked": x.checked(located, read)})
            })
            .collect();
        let previewed = self.wanted_preview().is_none();
        let located: serde_json::Map<String, Value> = c.xref_paths.iter().map(|(n, p)| (n.clone(), json!(p))).collect();
        Some(json!({
            "xrefs": xrefs,
            "xrefPaths": located,
            "previewed": previewed,
            "previewError": self.preview_refused.as_ref().filter(|_| previewed),
            "mode": if self.place.is_some() { "place" } else { "open" },
            "layouts": self.layouts,
            "layout": c.layout,
            "units": self.units,
            "version": self.version,
            "fit": c.fit,
            "unit": c.unit.label(),
            "scale": c.scale,
            "scaleLineweights": c.scale_lineweights,
            "center": c.center,
            "mergeLayers": c.merge_layers,
        }))
    }

    super::batch::sets_all_or_none!(choices);

    /// The layout is kept as typed: a layout the file lacks is refused when OK imports, with the
    /// dialog still open.
    fn set_json_field(&mut self, ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let rejected = || FieldRefusal::Rejects(&value).message(field);
        let flag = || value.as_bool().ok_or_else(rejected);
        // The waiting OK imports with the choices it filed.
        if self.held.is_waiting() {
            return Err(format!("field `{field}`: OK is waiting for its import"));
        }
        let c = &mut self.choices;
        match field {
            "layout" => c.layout = value.as_str().ok_or_else(rejected)?.to_owned(),
            "unit" => c.unit = read_scale_unit(&value).ok_or_else(rejected)?,
            "scale" => c.scale = number_in(field, &value, scale_range())?,
            "fit" => c.fit = flag()?,
            "scaleLineweights" => c.scale_lineweights = flag()?,
            "center" => c.center = flag()?,
            "mergeLayers" => c.merge_layers = flag()?,
            // Each named reference of the drawing is read from the path given for it.
            "xrefPaths" => {
                let given = value.as_object().ok_or_else(rejected)?;
                let mut located: Vec<(String, String)> = vec![];
                for (name, path) in given {
                    let path = path.as_str().filter(|p| !p.trim().is_empty()).ok_or_else(rejected)?;
                    // Names match in any case, as the import matches them; the row's name is kept.
                    let upper = name.to_uppercase();
                    let Some(row) = self.xrefs.iter().find(|x| x.name.to_uppercase() == upper) else {
                        return Err(format!("field `xrefPaths`: the drawing has no external reference `{name}`"));
                    };
                    // The import leaves out a reference whose full name is past the limit.
                    if row.name.len() > vectorcraft_cad::MAX_XREF_NAME {
                        return Err(format!(
                            "field `xrefPaths`: external reference names longer than {} bytes are not read",
                            vectorcraft_cad::MAX_XREF_NAME
                        ));
                    }
                    // A relative path is taken from the working folder, as the import takes it.
                    let path = std::path::absolute(path).map_or_else(|_| path.to_string(), |p| p.to_string_lossy().into_owned());
                    match located.iter().find(|(n, _)| *n == row.name) {
                        Some((_, other)) if *other != path => {
                            return Err(format!("field `xrefPaths`: two different paths are given for the external reference `{}`", row.name));
                        }
                        Some(_) => {}
                        None => located.push((row.name.clone(), path)),
                    }
                }
                // The previews and OK read the files, and the drawings they name, in the dialog's
                // scope: a request that may read less than the dialog does can't give them.
                if !located.is_empty() && !self.scope.clone().within_current().same_reads(&self.scope) {
                    return Err("field `xrefPaths`: this request may read fewer files than the dialog, so it can't locate references".into());
                }
                c.xref_paths = located;
            }
            _ => return Err(format!("unknown field `{field}`")),
        }
        ctx.request_repaint();
        Ok(())
    }
}

impl HoldsOk for DxfImportDialog {
    type Answer = DxfChoices;

    /// OK always files its choices for the app to judge.
    fn held_ok(self) -> Self {
        self
    }

    fn take_ok(&mut self) -> Option<DxfChoices> {
        // Keep OK filed until the matching preview has kept its reference conversions, or has told whether
        // the scale or the layout of a large drawing, which opens once the dialog is closed, is refused.
        // Fitted art is never refused for its scale, nor a layout that the drawing lists.
        let layout = self.choices.layout.trim();
        let refusable = !self.choices.fit || !self.layouts.iter().any(|name| name.eq_ignore_ascii_case(layout));
        let opens_later = self.place.is_none() && refusable && matches!(self.file.file, Held::OnDisk(_));
        if crate::opening::available() && (opens_later || !self.xrefs.is_empty()) && self.wanted_preview().is_some() {
            return None;
        }
        self.held.take()
    }

    fn answer_ok(&mut self, answer: Result<(), Label>) {
        self.held.answer(answer);
    }
}

/// The file the dialog shows as found for reference `x`, located at `located` if a file was
/// located for it: the one the preview read, from the references it `read`. A file that is missing,
/// isn't a drawing or is too large has none. While the preview has yet to run, or when it
/// failed, `read` is `None`: a located reference has none, and any other shows `x.found`,
/// which the dialog looked for when it opened without reading it.
fn shown_file<'a>(x: &'a XrefRow, located: Option<&'a str>, read: Option<&'a PreviewReads>) -> Option<&'a str> {
    // Names match in any case, as the import matches them.
    let upper = x.name.to_uppercase();
    match read.map(|r| r.files.iter().find(|(n, _)| n.to_uppercase() == upper)) {
        Some(Some((_, file))) => Some(file.as_str()),
        Some(None) => None,
        None if located.is_some() => None,
        None => x.found.as_deref(),
    }
}

/// Is `ext` the extension (or format id) of a drawing this dialog opens (DXF, or DWG converted to
/// DXF)?
pub(crate) fn is_drawing_ext(ext: &str) -> bool {
    ext == "dxf" || is_dwg_ext(ext)
}

/// Is `ext` the extension (or format id) of a DWG drawing: `.dwg`, a `.dws` standards file or a
/// `.dwt` template?
pub(crate) fn is_dwg_ext(ext: &str) -> bool {
    fileio::readable_format(ext).is_some_and(|f| fileio::reads_as_dwg(f.id))
}

/// Open `file` (or place it with the `file.place` params `place`) through the dialog when it
/// is a DXF or DWG drawing; false when it isn't (or can't be read: the loader then says why).
pub fn offer(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<String>, place: Option<&Value>) -> bool {
    offer_read(app, name, file, (path, ReadOrigin::default()), place)
}

/// [`offer`] of a file at `path` that was `origin` when it was read.
fn offer_read(
    app: &mut VectorcraftApp,
    name: &str,
    file: FileBytes<'_>,
    (path, origin): (Option<String>, ReadOrigin),
    place: Option<&Value>,
) -> bool {
    let Some(info) = drawing_info(name, FileSource::Borrowed(file.bytes())) else { return false };
    show(app, name, Drawing::new(Held::Bytes(file.to_shared()), origin), path, place, &info, None)
}

/// [`offer`] of `file`, opened at `path` and left on disk, to open it. The dialog's previews and OK read it
/// there in chunks.
pub(super) fn offer_on_disk(app: &mut VectorcraftApp, path: &str, file: &Arc<OpenFile>) -> bool {
    let file = Held::OnDisk(Arc::clone(file));
    let Some(info) = drawing_info(path, file.source()) else { return false };
    show(app, path, Drawing::new(file, ReadOrigin::default()), Some(path.to_string()), None, &info, None)
}

/// Whether [`offer`] asks about `bytes`: a drawing that can be read.
pub(super) fn asks(name: &str, bytes: &[u8]) -> bool {
    drawing_info(name, FileSource::Borrowed(bytes)).is_some()
}

/// What `file` holds when it is a DXF or DWG drawing that can be read.
fn drawing_info(name: &str, file: FileSource<'_>) -> Option<vectorcraft_cad::DxfInfo> {
    if !is_drawing(name, file.head()) {
        return None;
    }
    let info = vectorcraft_cad::info_of(file).ok();
    file.finish().ok()?;
    info
}

/// Whether the file `name` is a drawing that its import options leave on disk ([`MAX_HELD`]).
pub(crate) fn stays_on_disk(name: &str, file: &OpenFile) -> bool {
    file.len() > MAX_HELD && is_drawing(name, file.head())
}

/// Whether the file `name`, which starts with `head`, is a DXF or DWG drawing.
pub(crate) fn is_drawing(name: &str, head: &[u8]) -> bool {
    fileio::detect(name, head).is_some_and(|f| is_drawing_ext(f.id))
}

/// What Locate… asks for: a DXF drawing, or a DWG drawing in a build that converts them (`dwg`).
fn reference_request(dwg: bool) -> PickRequest {
    let request = PickRequest::open("dxf");
    if dwg { request.filter(tl!("DXF and DWG Drawings"), &["dxf", "dwg"]) } else { request.filter("DXF", &["dxf"]) }
}

/// Whether `file` is a DWG drawing this build converts.
pub(crate) fn converts(file: &Held) -> bool {
    vectorcraft_cad::dwg::DECODES && vectorcraft_cad::is_dwg(file.source().head())
}

/// [`offer`] for a file the user opens or places where files are read off the UI thread: a DWG
/// drawing is converted, and a drawing left on disk is read, on a job of its own
/// ([`crate::opening::convert_drawing`]), and its dialog opens once that is done ([`converted`]) → true;
/// false for any other file. The file at `path` was `origin` when `file` was read.
pub(crate) fn convert_in_background(
    app: &mut VectorcraftApp,
    name: &str,
    file: &Held,
    (path, origin): (Option<String>, ReadOrigin),
    place: Option<&Value>,
) -> bool {
    let head = file.source().head();
    let takes = match file {
        Held::Bytes(_) => converts(file) && fileio::detect(name, head).is_some_and(|f| fileio::reads_as_dwg(f.id)),
        Held::OnDisk(_) => is_drawing(name, head),
    };
    if takes {
        crate::opening::convert_drawing(app, name, file.clone(), (path, origin), place.cloned());
    }
    takes
}

/// [`offer_place`] for a file the user places where files are read off the UI thread: a DWG
/// drawing is converted first, and a large one left on disk is read first ([`convert_in_background`])
/// → true; false when `p` names no such drawing. Place's checks run first, as for other files read for Place: a bad param, or a
/// selection that `replace` can't swap, is reported in the status bar at once and nothing is
/// converted (true).
pub fn convert_place_in_background(app: &mut VectorcraftApp, p: &Value) -> bool {
    let named = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension);
    if p.get("dxf").is_some() || !named.as_deref().is_some_and(is_drawing_ext) {
        return false;
    }
    let (name, file, path, origin) = match place_on_disk(app, p) {
        Some((path, file, origin)) => (path.clone(), file, Some(path), origin),
        // A DXF drawing in memory is read as its dialog opens.
        None if !vectorcraft_cad::dwg::DECODES || !named.as_deref().is_some_and(is_dwg_ext) => return false,
        None => {
            let Some(PlaceSource { name, bytes, path, origin }) = place_source(app, p, is_dwg_ext) else { return false };
            (name, Held::Bytes(bytes), path, origin)
        }
    };
    if matches!(file, Held::Bytes(_)) && !converts(&file) {
        return false;
    }
    if p.get("replace").and_then(Value::as_bool) == Some(true) {
        // The edit the tool computes on another thread comes first: the object Replace swaps is the
        // one selected after it.
        let r = app.session.finish_tool_edit();
        crate::canvas::apply_requests(app, r);
    }
    if let Err(e) = app.session.prepare_place(p) {
        app.status(e.to_string());
        return true;
    }
    convert_in_background(app, &name, &file, (path, origin), Some(p))
}

/// The drawing that the `path` of `file.place`'s params `p` names, when it stays on disk
/// ([`crate::placing::on_disk_to_ask`]): its path, the file and what it was then.
fn place_on_disk(app: &VectorcraftApp, p: &Value) -> Option<(String, Held, ReadOrigin)> {
    crate::placing::on_disk_to_ask(app, p, is_drawing)
}

/// A drawing read off the UI thread ([`convert_in_background`]): its dialog opens, to
/// place it with the `file.place` params `place` where `placement` says, or else to open it (it
/// goes on the recent files once it opens); a drawing that can't be read is reported. The file at
/// `path` was `origin` when it was read. `hidden`: the read went on without the progress window, and so
/// does the one that OK starts.
pub(crate) fn converted(
    app: &mut VectorcraftApp,
    name: &str,
    conversion: crate::opening::Conversion,
    (path, origin): (Option<String>, ReadOrigin),
    place: Option<&Value>,
    placement: Option<crate::opening::Placement>,
    hidden: bool,
) {
    let (file, info) = conversion;
    match info {
        Ok((info, held)) => {
            let file = Drawing::new(file, origin);
            let asked = show(app, name, file, path.clone(), place, &info, Some(Converted { held, placement, hidden }));
            if asked && place.is_none() {
                super::import_opens::note_asked(app, path.as_deref());
            }
        }
        Err(e) if place.is_some() => app.status(e),
        Err(e) => io::report_open_error(app, &fileio::file_name(name), &e),
    }
}

/// Open the dialog for `file`, the drawing `info` describes (see [`offer`]), with what its
/// conversion off the UI thread brings, if it was converted there.
fn show(
    app: &mut VectorcraftApp,
    name: &str,
    file: Arc<Drawing>,
    path: Option<String>,
    place: Option<&Value>,
    info: &vectorcraft_cad::DxfInfo,
    converted: Option<Converted>,
) -> bool {
    let mut choices = DxfChoices {
        layout: info.layouts.first().cloned().unwrap_or_else(|| "Model".into()),
        unit: info.unit,
        scale: info.scale,
        ..DxfChoices::default()
    };
    if let Some(last) = app.ui.dxf_import.as_object() {
        let slots = [&mut choices.fit, &mut choices.scale_lineweights, &mut choices.center, &mut choices.merge_layers];
        for (key, slot) in REMEMBERED.into_iter().zip(slots) {
            if let Some(v) = last.get(key).and_then(Value::as_bool) {
                *slot = v;
            }
        }
    }
    let can_pick = !io::is_web(app) && file_asks::can(app, PickKind::Open);
    let place = place.map(|p| other_place_params(p, &["dxf"]));
    let dialog = DxfImportDialog::new(place.clone(), file.clone(), info, choices, path.clone(), can_pick);
    let source = Source { place, name: name.to_string(), path, file, converted };
    // OK reads the references in the file access scope the previews read them in, narrowed to that of the caller that
    // gives it.
    let (scope, apart) = (dialog.scope.clone(), crate::closed_docs::is_apart(app));
    open_held(app, dialog, move |app, choices| {
        let open = |app: &mut VectorcraftApp| confirm(app, &source, choices);
        scope.clone().within_current().run(|| crate::closed_docs::opening_apart(app, apart, open))
    })
    .is_some()
}

/// `file.place` with params `p` asks first (true) when they name a `.dxf`, `.dwg`, `.dws` or `.dwt`
/// drawing and no `dxf` options.
pub fn offer_place(app: &mut VectorcraftApp, p: &Value) -> bool {
    let named = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension);
    if p.get("dxf").is_some() || !named.as_deref().is_some_and(is_drawing_ext) {
        return false;
    }
    if let Some((path, file, origin)) = place_on_disk(app, p) {
        let Some(info) = drawing_info(&path, file.source()) else { return false };
        return show(app, &path, Drawing::new(file, origin), Some(path.clone()), Some(p), &info, None);
    }
    let Some(PlaceSource { name, bytes, path, origin }) = place_source(app, p, is_drawing_ext) else { return false };
    offer_read(app, &name, (&bytes).into(), (path, origin), Some(p))
}

/// The `dxf` options a drawing `file.place` params `p` name is placed with when Show Import Options
/// is off: the choices confirmed last (fit, lineweights, centring, layers), the drawing at 1:1 in
/// its own unit. `None` when `p` names no DXF or DWG drawing ([`is_drawing_ext`]) or already gives
/// `dxf` options.
pub fn last_options(app: &VectorcraftApp, p: &Value) -> Option<Value> {
    let named = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).map(fileio::extension);
    if p.get("dxf").is_some() || !named.as_deref().is_some_and(is_drawing_ext) {
        return None;
    }
    Some(remembered(app))
}

/// The `dxf` options of the choices confirmed last (fit, lineweights, centring, layers; `{}` when
/// none was).
pub fn remembered(app: &VectorcraftApp) -> Value {
    let last = app.ui.dxf_import.as_object();
    Value::Object(REMEMBERED.iter().filter_map(|k| last?.get(*k).filter(|v| v.is_boolean()).map(|v| (k.to_string(), v.clone()))).collect())
}

/// The `dxf` options of `document.open` and `file.place` the choices set.
fn options(c: &DxfChoices) -> Value {
    let mut o = json!({
        "layout": c.layout,
        "fit": c.fit,
        "scaleLineweights": c.scale_lineweights,
        "center": c.center,
        "mergeLayers": c.merge_layers,
    });
    if !c.fit {
        o["unit"] = json!(c.unit.label());
        o["scale"] = json!(c.scale);
    }
    if !c.xref_paths.is_empty() {
        o["xrefPaths"] = Value::Object(c.xref_paths.iter().map(|(n, p)| (n.clone(), json!(p))).collect());
    }
    o
}

/// OK: open or place the drawing with the choices; an error keeps the dialog open.
fn confirm(app: &mut VectorcraftApp, source: &Source, choices: &DxfChoices) -> Result<(), String> {
    let shown = |d: &DxfImportDialog| {
        let refused = d.shown_refusal().filter(|_| d.choices == *choices);
        (d.xref_held.clone(), refused, !d.xrefs.is_empty())
    };
    let (xref_held, preview_refusal, has_references) =
        app.dialogs().and_then(|windows| windows.with(|h| h.get::<DxfImportDialog>().map(shown))).unwrap_or_default();
    let dxf = options(choices);
    let remembered = Value::Object(REMEMBERED.iter().map(|k| (k.to_string(), dxf[*k].clone())).collect());
    match &source.place {
        Some(place) => {
            let placement = source.converted.as_ref().and_then(|c| c.placement.as_ref());
            if let Some(placement) = placement {
                placement.check(app)?;
            }
            app.ui.dxf_import = remembered;
            let mut p = with_file(place, source.path.as_deref(), &source.name, source.file.file.source().head());
            p["dxf"] = dxf;
            // Where new art goes now is taken before Replace selects the object it swaps again.
            let current = placement.and_then(|_| crate::placing::Insertion::of(app));
            // A drawing converted off the UI thread replaces the object selected when Place
            // started, selected again, unless it changed meanwhile. When the drawing is not placed,
            // the user's selection comes back.
            let mut user_selection = None;
            if let Some((old, node)) = placement.and_then(|pl| pl.replaced.as_ref()) {
                let st = app.session.doc().map_err(|e| e.to_string())?;
                if st.doc.node(*old) != Some(node) {
                    return Err("replace: the object to replace was changed or deleted".into());
                }
                if st.selection.objects != [*old] || st.selection.symbol_part.is_some() {
                    let user = st.selection.clone();
                    app.session.execute("select.set", &json!({ "ids": [old.0] })).map_err(|e| e.to_string())?;
                    let st = app.session.doc().map_err(|e| e.to_string())?;
                    user_selection = Some(crate::placing::Reselect {
                        doc: st.uid,
                        swapped: st.selection.clone(),
                        selections: st.selections,
                        art: st.doc.clone(),
                        isolation: st.isolation,
                        user,
                    });
                }
            }
            // It goes where new art went when Place started, and what the user changed since is
            // kept, as for other files read for Place.
            let restore = placement.and_then(|pl| pl.insertion.clone()).map(|insertion| {
                let insertion = insertion.or_now(current.as_ref(), app, false);
                insertion.clone().set(app);
                insertion
            });
            if source.converted.is_some() || !xref_held.is_empty() {
                app.placing.keep_next = Some(Box::new(crate::placing::ConversionHolds {
                    _drawing: source.converted.as_ref().and_then(|c| c.held.clone()),
                    _references: xref_held,
                }));
            }
            app.placing.select_on_failure = user_selection.clone();
            app.placing.hidden_next = source.converted.as_ref().is_some_and(|c| c.hidden);
            let r = crate::place::run_from_dialog(app, &p, source.path.as_deref(), source.file.file.clone(), &source.file.origin);
            app.placing.keep_next = None;
            app.placing.select_on_failure = None;
            app.placing.hidden_next = false;
            if let (Some(current), Some(insertion)) = (current, restore) {
                current.restore_changed(&insertion, app);
            }
            if r.is_err()
                && let Some(back) = &user_selection
            {
                crate::placing::reselect(app, back);
            }
            r
        }
        None => {
            app.ui.dxf_import = remembered;
            let p = json!({ "dxf": dxf });
            match &source.file.file {
                Held::Bytes(bytes) => io::open_document(app, &source.name, bytes, source.path.clone(), &p).map(|_| ()),
                // The files of its external references can have changed since the preview refused the scale: it is
                // read again here, where an error keeps the dialog open.
                Held::OnDisk(file) if has_references && preview_refusal.is_some() => {
                    io::open_document_on_disk(app, &source.name, file, &p).map(|_| ())
                }
                // Asked for off the UI thread, it is read there too, and the conversions last until it is.
                Held::OnDisk(file) if source.converted.is_some() && crate::opening::available() => {
                    // A scale that the preview of these choices refused keeps the dialog open.
                    if let Some(refused) = preview_refusal {
                        return Err(refused);
                    }
                    let file = file.again();
                    let conversions = (source.converted.as_ref().and_then(|c| c.held.clone()), xref_held);
                    let hidden = source.converted.as_ref().is_some_and(|c| c.hidden);
                    let then: crate::opening::Then = Box::new(move |_| drop(conversions));
                    crate::opening::start_with_then(app, &source.name, file.into(), p, hidden, Some(then));
                    Ok(())
                }
                Held::OnDisk(file) => io::open_document_on_disk(app, &source.name, file, &p).map(|_| ()),
            }
        }
    }
}

/// Imports the drawing with the current choices, as OK does, on a job, then renders the matching revision.
/// A layout that can't be read gets an empty picture, so it isn't read again.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(windows) = app.dialogs() else { return };
    windows.with(|h| {
        if let Some(dialog) = h.get_mut::<DxfImportDialog>() {
            // A stale preview that has ended lets go of its result now, whatever else this pump does.
            dialog.stale_running();
            dialog.board = dialog.place.clone().and_then(|mut place| {
                crate::place::default_at(app, &mut place);
                vectorcraft_engine::cmd::place::target_board(crate::place::target_doc(app, &place)?, &place)
            });
        }
    });
    let ready = windows.with(|h| {
        let dialog = h.get_mut::<DxfImportDialog>()?;
        let (key, pending, _) = dialog.pending_preview.as_ref()?;
        let imported = match pending.try_recv() {
            Ok(imported) => imported,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(crate::background::WORKER_STOPPED.into()),
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
        };
        let key = *key;
        dialog.pending_preview = None;
        (dialog.wanted_preview() == Some(key)).then_some((key, imported))
    });
    if let Some((key, result)) = ready {
        show_preview(app, ctx, key, result);
    }
    let wanted = windows.with(|h| {
        let dialog = h.get_mut::<DxfImportDialog>()?;
        // The preview of choices changed since is canceled at once and left to end, also when the picture
        // of the current choices is there already. The current choices' preview starts now, unless two
        // canceled ones still run: then it waits for one of them to end, which a conversion of a
        // referenced DWG drawing bounds.
        let wanted = dialog.wanted_preview();
        dialog.cancel_unwanted(wanted);
        let wanted = wanted?;
        if dialog.pending_preview.is_some() || dialog.stale_running() > 1 {
            return None;
        }
        let size = dialog.board.map(|(size, _)| (size.width, size.height));
        let cmd = if dialog.place.is_some() { "file.place" } else { "document.open" };
        Some((wanted, dialog.file.clone(), cmd, options(&dialog.choices), size, dialog.path.clone(), dialog.scope.clone()))
    });
    // References are read in the file access scope the dialog was opened in.
    let Some((key, file, cmd, dxf, board, path, scope)) = wanted else { return };
    let import = move || import_preview(file.file.source(), cmd, &dxf, board, path.as_deref());
    if crate::opening::available() {
        let (sender, pending) = mpsc::channel();
        let token = CancelToken::new();
        let import = {
            let token = token.clone();
            move || cancel::scope(&token, None, import)
        };
        windows.with(|h| {
            if let Some(dialog) = h.get_mut::<DxfImportDialog>() {
                dialog.pending_preview = Some((key, pending, CancelOnDrop(token)));
            }
        });
        let reply = PreviewReply { sender: Some(sender), ctx: ctx.clone() };
        app.jobs().spawn(
            "vectorcraft-dxf-preview",
            Box::new(move || {
                // A panic reads as it does when Open or Place reports one.
                let failed = |msg| Err(vectorcraft_engine::EngineError::Internal { cmd: cmd.into(), msg }.to_string());
                let imported = scope.run(|| vectorcraft_engine::guard::catch_panic(import)).unwrap_or_else(failed);
                reply.send(imported);
            }),
        );
        return;
    }
    // Without threads the import runs here, on the UI thread: Cancel and Escape wait for it.
    // External references show as the import reads them.
    // The referenced DWG conversions are kept for OK, as a preview on a job keeps them.
    let result = scope.run(import);
    show_preview(app, ctx, key, result);
}

/// Imports the drawing `file`, at `path` when it has one, with the `dxf` options OK gives it. Fitted
/// art fills an artboard of the size `board` when there is one, as `file.place` fits it.
fn import_preview(file: FileSource<'_>, cmd: &str, dxf: &Value, board: Option<(f64, f64)>, path: Option<&str>) -> PreviewImport {
    let (mut o, options_refused) = match fileio::dxfimport::options(cmd, Some(dxf)) {
        Ok(o) => (o, None),
        Err(why) if dxf.get("fit").and_then(Value::as_bool) == Some(false) => {
            let why = why.to_string();
            let mut fitted = dxf.as_object().cloned().unwrap_or_default();
            fitted.insert("fit".into(), json!(true));
            fitted.remove("scale");
            let Ok(o) = fileio::dxfimport::options(cmd, Some(&Value::Object(fitted))) else { return Err(why) };
            (o, Some(why))
        }
        Err(why) => return Err(why.to_string()),
    };
    if let Some(size) = board {
        o.fit_to = size;
    }
    // OK refuses the options before it reads the drawing, so their reason comes first.
    match fileio::dxfimport::import_drawing_held(file, &o, path) {
        Ok((imported, held, scale_refused)) => Ok((imported, held, options_refused.or(scale_refused))),
        Err(why) => Err(options_refused.unwrap_or(why)),
    }
}

/// Renders the preview import `result` of the current choices, whose revision is `key`, and hands
/// it to the dialog with the references it read. A drawing that can't be imported gets an empty picture
/// and the reason.
fn show_preview(app: &mut VectorcraftApp, ctx: &egui::Context, key: Revision, result: PreviewImport) {
    let Some(windows) = app.dialogs() else { return };
    let (mut imported, held, refused) = match result {
        Ok((imported, held, refused)) => (Some(imported), held, refused),
        Err(why) => (None, Vec::new(), Some(why)),
    };
    let image = imported
        .as_mut()
        .and_then(|r| {
            let doc = &mut r.document;
            let (region, board) = windows.with(|h| {
                let dialog = h.get::<DxfImportDialog>()?;
                dialog.shown_part(doc, dialog.choices.fit || refused.is_some())
            })?;
            doc.artboards.first_mut()?.rect = region;
            let mut image = render_preview(app, ctx, doc)?;
            if let Some(board) = board {
                let scale = preview_scale(region, ctx.pixels_per_point());
                dim_outside_artboard(Arc::make_mut(&mut image), region, board, scale);
            }
            Some(image)
        })
        .unwrap_or_else(empty_preview);
    let reason = windows.with(|h| {
        let dialog = h.get_mut::<DxfImportDialog>()?;
        dialog.add_missing_xrefs(imported.as_ref());
        dialog.xref_held = held;
        dialog.preview_refused = refused.clone();
        dialog.set_preview(key, image);
        refused
    });
    // The reason shows away from the control being used.
    if let Some(reason) = reason {
        announce(ctx, crate::i18n::msg(&reason), Politeness::Polite);
    }
}

/// Dims `image`, a picture of `region` at `scale` pixels per point, outside `board`.
fn dim_outside_artboard(image: &mut ColorImage, region: Rect, board: Rect, scale: f64) {
    let width = image.size[0];
    let dim = |channel: u8| (f32::from(channel) * OFF_ARTBOARD_FACTOR).round() as u8;
    for (i, pixel) in image.pixels.iter_mut().enumerate() {
        let x = region.x0 + ((i % width) as f64 + 0.5) / scale;
        let y = region.y0 + ((i / width) as f64 + 0.5) / scale;
        if !board.contains(Point::new(x, y)) {
            *pixel = Color32::from_rgba_premultiplied(dim(pixel.r()), dim(pixel.g()), dim(pixel.b()), pixel.a());
        }
    }
}

/// The picture of a layout that can't be read.
fn empty_preview() -> Arc<ColorImage> {
    Arc::new(ColorImage::filled([1, 1], Color32::TRANSPARENT))
}

#[cfg(test)]
pub(super) mod tests {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use super::super::text_import::test_support as host;
    use super::*;

    include!("../tests/support/dialogs/dxf_import/tests.rs");

    #[test]
    fn import_scale_unit_must_be_in_the_scale_menu() {
        let panel = actual_dialog();
        let app = panel.app();
        set(&app, "unit", json!("cm"));
        let before = host::fields(&app, KIND);
        assert_eq!(before["unit"], "Centimeters");
        assert!(host::try_set(&app, KIND, "unit", json!(Unit::FeetInches.label())).unwrap_err().contains("`unit`"));
        assert_eq!(host::fields(&app, KIND), before);
    }

    fn preview_key(panel: &Panel) -> Option<Revision> {
        panel.app().dialogs().unwrap().with(|host| host.get::<DxfImportDialog>().unwrap().preview.as_ref().map(|(key, _)| *key))
    }

    fn canceled_choice_keeps_the_original_import(field: &str) {
        let mut panel = actual_dialog();
        let original = host::fields(&panel.app(), KIND);
        let model = preview_key(&panel);
        assert!(model.is_some(), "the model space is previewed");
        panel.click_role(field, Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.frame();
        let changed = host::fields(&panel.app(), KIND);
        if field == "Layout" {
            assert_eq!(changed["layout"], "Layout1");
            assert!(preview_key(&panel).is_some_and(|key| Some(key) != model), "the proposed layout is previewed");
        } else {
            assert_eq!(changed["unit"], "Centimeters");
        }
        panel.key(Key::Escape, Modifiers::NONE);
        panel.frame();
        assert_eq!(host::fields(&panel.app(), KIND), original, "Escape restores the choices normal OK will import");
        assert_eq!(preview_key(&panel), model);
        accept_and_check_width(&mut panel, Unit::Millimeters, 100.0 * Unit::Millimeters.points());
    }

    #[test]
    fn locate_offers_dwg_drawings_only_in_a_build_that_converts_them() {
        assert_eq!(reference_request(true).filters[0].extensions, ["dxf", "dwg"]);
        assert_eq!(reference_request(false).filters[0].extensions, ["dxf"]);
    }

    #[test]
    fn actual_layout_popup_escape_restores_the_preview_and_import() {
        canceled_choice_keeps_the_original_import("Layout");
    }

    #[test]
    fn actual_unit_popup_escape_restores_the_import_unit() {
        canceled_choice_keeps_the_original_import("Unit");
    }

    /// Three filled squares over each other: red on layer A, green on B, then blue on A.
    fn interleaved_layers() -> Vec<u8> {
        let mut pairs = vec![(0, "SECTION"), (2, "ENTITIES")];
        for (layer, color) in [("A", "1"), ("B", "3"), ("A", "5")] {
            pairs.extend([(0, "SOLID"), (8, layer), (62, color)]);
            pairs.extend([(10, "0"), (20, "0"), (11, "10"), (21, "0"), (12, "0"), (22, "10"), (13, "10"), (23, "10")]);
        }
        pairs.extend([(0, "ENDSEC"), (0, "EOF")]);
        pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
    }

    /// The primary color stronger than the others in the middle of `image`; `none` for white, gray or nothing drawn.
    fn middle(image: &ColorImage) -> &'static str {
        let [w, h] = image.size;
        let c = image.pixels[h / 2 * w + w / 2];
        let (r, g, b) = (c.r(), c.g(), c.b());
        if r > g.max(b) {
            "red"
        } else if g > r.max(b) {
            "green"
        } else if b > r.max(g) {
            "blue"
        } else {
            "none"
        }
    }

    #[test]
    fn the_preview_stacks_merged_layers_as_ok_imports_them() {
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 800.0));
        let previewed = |panel: &Panel| {
            let image = panel.app().dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().preview.as_ref().map(|(_, i)| i.clone()));
            middle(&image.expect("the drawing is previewed"))
        };
        // Separate layers stack in the order their art first comes in; merged art stacks in the order it comes in.
        for (merge, top) in [(false, "green"), (true, "blue")] {
            io::open_bytes(&mut panel.app(), "stack.dxf", &interleaved_layers(), None).unwrap();
            panel.frame();
            assert_eq!(previewed(&panel), "green");
            // On, off and on again: each click redraws the preview.
            let clicks: &[&str] = if merge { &["blue", "green", "blue"] } else { &[] };
            for clicked in clicks {
                panel.click("Merge Layers");
                panel.frame();
                assert_eq!(previewed(&panel), *clicked);
            }
            assert_eq!(host::fields(&panel.app(), KIND)["mergeLayers"], merge);
            assert_eq!(previewed(&panel), top, "merge: {merge}");
            panel.click("OK");
            panel.frame();
            assert!(!host::is_open(&panel.app(), KIND));
            let mut app = panel.app();
            let ctx = app.ui_ctx.clone().unwrap();
            let doc = app.session.active().unwrap().doc.clone();
            assert_eq!(middle(&render_preview(&mut app, &ctx, &doc).unwrap()), top, "OK imports what was previewed, merge: {merge}");
        }
    }

    /// A millimeter drawing of a red rectangle from (20, 20) to (80, 60), its outline 2 mm wide.
    fn outlined() -> Vec<u8> {
        outlined_drawing(false)
    }

    fn outlined_drawing(hidden_line: bool) -> Vec<u8> {
        let mut pairs = vec![(0, "SECTION"), (2, "HEADER"), (9, "$INSUNITS"), (70, "4"), (0, "ENDSEC")];
        if hidden_line {
            pairs.extend([(0, "SECTION"), (2, "TABLES"), (0, "TABLE"), (2, "LAYER"), (0, "LAYER")]);
            pairs.extend([(2, "Off"), (70, "0"), (62, "-1"), (0, "ENDTAB"), (0, "ENDSEC")]);
        }
        pairs.extend([(0, "SECTION"), (2, "ENTITIES")]);
        pairs.extend([(0, "LWPOLYLINE"), (8, "0"), (62, "1"), (370, "200"), (90, "4"), (70, "1")]);
        for (x, y) in [("20", "20"), ("80", "20"), ("80", "60"), ("20", "60")] {
            pairs.extend([(10, x), (20, y)]);
        }
        if hidden_line {
            pairs.extend([(0, "LINE"), (8, "Off"), (10, "10000"), (20, "30"), (11, "10000"), (21, "50")]);
        }
        pairs.extend([(0, "ENDSEC"), (0, "EOF")]);
        pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes()
    }

    /// The picture the open dialog shows once its preview has run.
    fn previewed(app: &mut VectorcraftApp) -> Arc<ColorImage> {
        let ctx = app.ui_ctx.clone().unwrap();
        pump(app, &ctx);
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get::<DxfImportDialog>().unwrap();
            assert!(dialog.wanted_preview().is_none(), "the current choices are previewed");
            dialog.preview.as_ref().unwrap().1.clone()
        })
    }

    /// The first artboard and its art.
    fn document_picture(app: &mut VectorcraftApp, ctx: &egui::Context, mut doc: vectorcraft_doc::Document) -> Arc<ColorImage> {
        let board = doc.artboards[0].rect;
        let region = vectorcraft_render::encode::art_bounds(&doc).map_or(board, |art| board.union(art));
        doc.artboards[0].rect = region;
        let mut image = render_preview(app, ctx, &doc).unwrap();
        dim_outside_artboard(Arc::make_mut(&mut image), region, board, preview_scale(region, ctx.pixels_per_point()));
        image
    }

    fn active_picture(app: &mut VectorcraftApp) -> Arc<ColorImage> {
        let ctx = app.ui_ctx.clone().unwrap();
        let doc = (*app.session.active().unwrap().doc).clone();
        document_picture(app, &ctx, doc)
    }

    /// Where `image` shows red art.
    fn inked(image: &ColorImage) -> Vec<bool> {
        image.pixels.iter().map(|c| c.a() > 0 && c.g() < 128).collect()
    }

    /// Whether the pictures match in size, ink, and dimming, allowing a few edge pixels to differ.
    fn alike(a: &ColorImage, b: &ColorImage) -> bool {
        if a.size != b.size {
            return false;
        }
        let (ink_a, ink_b) = (inked(a), inked(b));
        let dimmed = |c: &Color32| c.a() > 0 && (128..255).contains(&c.g());
        let ink_diff = ink_a.iter().zip(&ink_b).filter(|(a, b)| a != b).count();
        let dim_diff = a.pixels.iter().zip(&b.pixels).filter(|(a, b)| dimmed(a) != dimmed(b)).count();
        let tolerance = ink_a.iter().filter(|on| **on).count() / 100;
        ink_diff <= tolerance && dim_diff <= tolerance
    }

    #[test]
    fn a_hidden_layer_does_not_shrink_a_placement_preview() {
        let picture = |hidden_line| {
            let mut app = host::app();
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let p = json!({
                "name": "outlined.dxf",
                "dataBase64": vectorcraft_format::base64_encode(&outlined_drawing(hidden_line)),
                "rect": [100, 100, 60, 40],
            });
            crate::place::run(&mut app, &p).unwrap();
            // At one point per unit, the line changes only the source artboard width.
            set(&app, "unit", json!("Points"));
            set(&app, "fit", json!(false));
            previewed(&mut app)
        };
        let plain = picture(false);
        assert!(inked(&plain).iter().filter(|on| **on).count() > plain.size[0], "the rectangle is large");
        assert!(alike(&plain, &picture(true)), "the rectangle stays large with the hidden line");
    }

    #[test]
    fn the_preview_shows_each_choice_as_ok_opens_it() {
        let mut app = host::app();
        // At 10 drawing units to the millimeter, a printed line width is thick next to the art.
        for (scale, field, value) in [
            (1.0, "scale", json!(10.0)),
            (10.0, "unit", json!("Centimeters")),
            (10.0, "scaleLineweights", json!(true)),
            (1.0, "center", json!(false)),
            (1.0, "fit", json!(true)),
        ] {
            app.ui.dxf_import = Value::Null;
            io::open_bytes(&mut app, "outlined.dxf", &outlined(), None).unwrap();
            set(&app, "scale", json!(scale));
            let before = previewed(&mut app);
            set(&app, field, value);
            let after = previewed(&mut app);
            assert!(inked(&after).contains(&true), "{field}: the art shows");
            assert!(!alike(&after, &before), "{field} changes the preview");
            host::confirm(&mut app, KIND).unwrap();
            assert!(alike(&after, &active_picture(&mut app)), "{field}: OK opens what was previewed");
        }
    }

    #[test]
    fn a_placed_drawings_preview_shows_it_on_the_artboard_it_goes_to() {
        let mut centered: Option<Arc<ColorImage>> = None;
        for (center, fit, scale) in [(false, false, 1.0), (true, true, 1.0), (true, false, 1.0), (true, false, 2.0)] {
            let mut app = host::app();
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let p = json!({
                "name": "outlined.dxf", "dataBase64": vectorcraft_format::base64_encode(&outlined()), "template": false, "at": [250, 170]
            });
            crate::place::run(&mut app, &p).unwrap();
            set(&app, "center", json!(center));
            set(&app, "fit", json!(fit));
            set(&app, "scale", json!(scale));
            let shown = previewed(&mut app);
            assert!(inked(&shown).contains(&true), "the art shows with center {center}, fit {fit}, scale {scale}");
            host::confirm(&mut app, KIND).unwrap();
            assert!(alike(&shown, &active_picture(&mut app)), "OK places what was previewed with center {center}, fit {fit}, scale {scale}");
            if center && !fit {
                if let Some(before) = &centered {
                    assert!(!alike(before, &shown), "scale changes the centered preview");
                }
                centered = Some(shown);
            }
        }
    }

    #[test]
    fn a_placed_drawings_preview_uses_the_artboard_under_the_view_center() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        app.run("artboard.new", json!({"x": 900, "y": 0, "width": 300, "height": 180})).unwrap();
        let second = app.session.active().unwrap().doc.artboards[1].rect;
        app.view_mut().unwrap().center = second.center();
        let p = json!({"name": "outlined.dxf", "dataBase64": vectorcraft_format::base64_encode(&outlined())});
        crate::place::run(&mut app, &p).unwrap();
        let shown = previewed(&mut app);
        let at = second.center() + Vec2::new(20.0, 0.0);
        app.view_mut().unwrap().center = at;
        assert!(!alike(&shown, &previewed(&mut app)), "the preview follows the placement point within the artboard");
        set(&app, "fit", json!(true));
        assert!(inked(&previewed(&mut app)).contains(&true), "the art shows");
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get::<DxfImportDialog>().unwrap();
            assert_eq!(dialog.board, Some((second.size(), at - second.origin())));
        });
        let fitted = previewed(&mut app);
        app.view_mut().unwrap().center = second.center();
        assert!(Arc::ptr_eq(&fitted, &previewed(&mut app)), "the fitted preview is reused when the view moves");
        host::confirm(&mut app, KIND).unwrap();
        let art = app.session.active().unwrap().doc.art_bounds().unwrap();
        assert!(second.contains(art.center()), "OK places the art on the previewed artboard");
    }

    #[test]
    fn a_dropped_drawings_preview_uses_the_document_it_was_dropped_on() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let doc = app.session.active().unwrap().uid;
        app.run("file.new", json!({"width": 300, "height": 180})).unwrap();
        let other = app.session.active_index().unwrap();
        let at = craft_geom::Point::new(300.0, 200.0);
        let drop = crate::place::DropTarget::Place(crate::place::DropAt { doc, reverts: 0, at, embed: false });
        crate::place::drop_files(&mut app, vec![(drop, ("outlined.dxf".into(), None, outlined()))]);
        app.session.set_active(other);
        previewed(&mut app);
        assert_eq!(app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().board), Some((Size::new(600.0, 400.0), at - Point::ORIGIN)));
    }

    #[test]
    fn a_set_scale_does_not_redraw_a_fitted_preview() {
        let mut app = host::app();
        io::open_bytes(&mut app, "outlined.dxf", &outlined(), None).unwrap();
        set(&app, "fit", json!(true));
        previewed(&mut app);
        set(&app, "scale", json!(10.0));
        let wanted = app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().wanted_preview());
        assert_eq!(wanted, None);
    }

    #[test]
    fn art_that_takes_another_place_previews_the_same_centered_or_not() {
        for place in [json!({"replace": true}), json!({"rect": [100, 100, 60, 40]})] {
            let mut app = host::app();
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let mut p = place.clone();
            p["name"] = json!("outlined.dxf");
            p["dataBase64"] = json!(vectorcraft_format::base64_encode(&outlined()));
            crate::place::run(&mut app, &p).unwrap();
            let centered = previewed(&mut app);
            assert!(inked(&centered).contains(&true), "{place}: the art shows");
            set(&app, "center", json!(false));
            assert!(alike(&previewed(&mut app), &centered), "{place}");
        }
    }

    /// The outlined rectangle moved to the left of the drawing's origin.
    fn left_of_origin() -> String {
        String::from_utf8(outlined()).unwrap().replace(" 10\n20\n", " 10\n-80\n").replace(" 10\n80\n", " 10\n-20\n")
    }

    #[test]
    fn an_opened_drawings_preview_shows_art_beside_the_artboard() {
        let mut app = host::app();
        io::open_bytes(&mut app, "left.dxf", left_of_origin().as_bytes(), None).unwrap();
        set(&app, "fit", json!(false));
        set(&app, "center", json!(false));
        let shown = previewed(&mut app);
        let ink = inked(&shown);
        assert!(ink.contains(&true), "the art outside the artboard shows");
        let [width, height] = shown.size;
        let row = height / 2 * width;
        let beside = row + width / 4;
        let on = row + 3 * width / 4;
        assert!(!ink[beside] && shown.pixels[beside].g() < shown.pixels[on].g(), "the area beside the artboard is dimmer");
        host::confirm(&mut app, KIND).unwrap();
        let doc = &app.session.active().unwrap().doc;
        assert!(doc.art_bounds().unwrap().x1 < doc.artboards[0].rect.x0, "the art lies left of the artboard");
        assert!(alike(&shown, &active_picture(&mut app)), "the preview shows the art and the artboard together");
    }

    #[test]
    fn a_placed_drawings_preview_shows_art_beside_the_artboard() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let p = json!({"name": "left.dxf", "dataBase64": vectorcraft_format::base64_encode(left_of_origin().as_bytes()), "template": false});
        crate::place::run(&mut app, &p).unwrap();
        set(&app, "center", json!(false));
        let shown = previewed(&mut app);
        let ink = inked(&shown);
        let width = shown.size[0];
        assert!(ink.iter().enumerate().any(|(i, on)| *on && i % width < width / 2), "the art shows");
        assert!(!ink.iter().enumerate().any(|(i, on)| *on && i % width >= width / 2), "the artboard shows empty beside it");
    }

    /// The choices stand beside the preview, and under it in a narrow window. In a short one the dialog scrolls to them.
    #[test]
    fn the_choices_go_under_the_preview_in_a_narrow_window() {
        let last = "Merge Layers";
        let drawing_in = |size: egui::Vec2| {
            let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
            panel.exact_window(size);
            io::open_bytes(&mut panel.app(), "plan.dxf", &drawing(), None).unwrap();
            for _ in 0..4 {
                panel.frame();
            }
            panel
        };
        let is_whole = |panel: &Panel, name: &str, role: Role| {
            let whole = panel.rect_role(name, role);
            panel.seen_rect_role(name, role).is_some_and(|seen| (seen.size() - whole.size()).length() < 1.0)
        };
        for (width, beside) in [(1200.0, true), (420.0, false)] {
            let panel = drawing_in(egui::vec2(width, 1200.0));
            let preview = panel.rect_role("Preview", Role::IMAGE);
            let layout = panel.rect_role("Layout", Role::COMBO_BOX);
            assert_eq!(layout.left() >= preview.right(), beside, "a window {width} wide: {preview:?} {layout:?}");
            assert_eq!(layout.top() >= preview.bottom(), !beside, "a window {width} wide: {preview:?} {layout:?}");
            for (name, role) in [("Layout", Role::COMBO_BOX), ("Scale", Role::SPIN_BUTTON), (last, Role::CHECK_BOX)] {
                assert!(is_whole(&panel, name, role), "{name} in a window {width} wide");
            }
        }

        let mut panel = drawing_in(egui::vec2(420.0, 360.0));
        assert!(!is_whole(&panel, last, Role::CHECK_BOX), "the check box is below the short window");
        panel.reveal(last);
        panel.frame();
        assert!(is_whole(&panel, last, Role::CHECK_BOX), "the dialog scrolls to the check box");
    }

    #[test]
    fn a_drawing_unit_with_a_refused_scale_previews_fitted() {
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 800.0));
        let drawing = String::from_utf8(outlined()).unwrap().replace("$INSUNITS\n 70\n4\n", "$INSUNITS\n 70\n18\n");
        io::open_bytes(&mut panel.app(), "astronomical-units.dxf", drawing.as_bytes(), None).unwrap();
        assert!(inked(&previewed(&mut panel.app())).contains(&true), "the fitted art shows");
        let refused = panel.app().dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().preview_refused.clone()).unwrap();
        assert!(refused.contains("dxf scale must be"), "{refused}");
        panel.frame();
        assert!(panel.shows(&refused), "the preview shows the scale error");
        assert_eq!(host::confirm(&mut panel.app(), KIND), Err(refused.clone()));

        set(&panel.app(), "layout", json!("No such layout"));
        assert_eq!(previewed(&mut panel.app()).size, [1, 1], "there is nothing to show");
        assert_eq!(host::fields(&panel.app(), KIND)["previewError"], json!(refused));
        assert_eq!(host::confirm(&mut panel.app(), KIND), Err(refused));
    }

    #[test]
    fn options_invalid_even_when_fitted_keep_the_first_error() {
        let cmd = "document.open";
        let dxf = json!({"fit": false, "scale": 1e7, "unit": "unknown"});
        let refused = fileio::dxfimport::options(cmd, Some(&dxf)).unwrap_err().to_string();
        let result = import_preview(FileSource::Borrowed(&outlined()), cmd, &dxf, None, None);
        assert_eq!(result.unwrap_err(), refused);
    }

    #[test]
    fn a_scale_the_canvas_cannot_hold_previews_the_drawing_fitted() {
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 800.0));
        io::open_bytes(&mut panel.app(), "outlined.dxf", &outlined(), None).unwrap();
        set(&panel.app(), "fit", json!(true));
        let fitted = previewed(&mut panel.app());
        set(&panel.app(), "fit", json!(false));
        set(&panel.app(), "scale", json!(1e-6));
        assert!(alike(&previewed(&mut panel.app()), &fitted));
        let refused = panel.app().dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().preview_refused.clone());
        let refused = refused.expect("the preview is not at the set scale");
        panel.frame();
        assert!(panel.shows(&refused), "the dialog says why OK refuses the scale");
        assert!(host::confirm(&mut panel.app(), KIND).is_err());
        set(&panel.app(), "scale", json!(1.0));
        previewed(&mut panel.app());
        // Past the time an announcement of the reason stays.
        panel.advance(1.0);
        panel.frame();
        assert!(!panel.shows(&refused), "a scale that fits clears the reason");
    }

    /// Why OK refuses the choices that are previewed, as the last preview found it.
    fn preview_refusal(app: &VectorcraftApp) -> Option<String> {
        app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().preview_refused.clone())
    }

    /// Gives the dialog a preview of its current choices whose result comes from the sender returned.
    fn running_preview(app: &VectorcraftApp) -> std::sync::mpsc::Sender<PreviewImport> {
        let (sender, pending) = std::sync::mpsc::channel();
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get_mut::<DxfImportDialog>().unwrap();
            dialog.preview = None;
            let wanted = dialog.wanted_preview().unwrap();
            dialog.pending_preview = Some((wanted, pending, CancelOnDrop(CancelToken::new())));
        });
        sender
    }

    #[test]
    fn a_drawing_that_cannot_be_imported_shows_why_under_its_empty_preview() {
        let mut panel = actual_dialog();
        set(&panel.app(), "layout", json!("No such layout"));
        assert_eq!(previewed(&mut panel.app()).size, [1, 1], "there is nothing to show");
        let refused = preview_refusal(&panel.app()).expect("the preview gives a reason");
        assert!(refused.contains("`No such layout`"), "{refused}");
        assert_eq!(host::fields(&panel.app(), KIND)["previewError"], json!(refused));
        panel.frame();
        assert!(panel.take_said().contains(&refused), "the reason is announced");
        // The announcement ends, and the text stays.
        panel.advance(1.0);
        panel.frame();
        assert!(panel.shows(&refused), "the dialog shows the reason before OK");
        let center = host::fields(&panel.app(), KIND)["center"].as_bool().unwrap();
        set(&panel.app(), "center", json!(!center));
        assert_eq!(host::fields(&panel.app(), KIND)["previewError"], Value::Null);
        assert_eq!(previewed(&mut panel.app()).size, [1, 1], "there is still nothing to show");
        panel.frame();
        assert!(panel.take_said().contains(&refused), "the same reason is announced again");
        assert_eq!(host::confirm(&mut panel.app(), KIND), Err(refused.clone()), "OK gives the same reason");
        set(&panel.app(), "layout", json!("Model"));
        previewed(&mut panel.app());
        assert_eq!(host::fields(&panel.app(), KIND)["previewError"], Value::Null);
        panel.advance(1.0);
        panel.frame();
        assert!(!panel.shows(&refused), "a layout the drawing has clears the reason");
    }

    #[test]
    fn dropping_a_preview_reply_disconnects_and_requests_repaint() {
        let ctx = egui::Context::default();
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        }
        assert!(!ctx.has_requested_repaint());
        let (sender, result) = mpsc::channel();
        drop(PreviewReply { sender: Some(sender), ctx: ctx.clone() });
        assert!(matches!(result.try_recv(), Err(mpsc::TryRecvError::Disconnected)));
        assert!(ctx.has_requested_repaint());
    }

    #[test]
    fn a_preview_job_that_fails_or_ends_without_a_result_gives_a_reason() {
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
            set(&app, "layout", json!("No such layout"));
            pump(&mut app, &ctx);
            assert_eq!(jobs.run_all(), 1);
            pump(&mut app, &ctx);
            let refused = preview_refusal(&app).expect("the job sends its reason");
            assert!(refused.contains("`No such layout`"), "{refused}");
            drop(running_preview(&app));
            pump(&mut app, &ctx);
            assert_eq!(preview_refusal(&app).as_deref(), Some(crate::background::WORKER_STOPPED));
        });
    }

    #[test]
    fn a_reference_only_the_preview_looks_for_is_not_shown_as_missing_before_it_has() {
        let (host_path, _moved, _gone) = missing_reference("not-looked-for");
        let mut panel = Panel::new(host::app(), crate::tests::picks::dialogs);
        panel.room(egui::vec2(1000.0, 900.0));
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut panel.app(), &host_path, &bytes, Some(host_path.clone())).unwrap();
        panel.app().dialogs().unwrap().with(|h| h.get_mut::<DxfImportDialog>().unwrap().xrefs[0].looked_for = false);
        let missing = "Not found: plan.dxf";
        let preview = running_preview(&panel.app());
        panel.frame();
        assert!(panel.shows("Searching…"));
        assert!(!panel.shows(missing));
        // The preview failed before it looked for the file.
        preview.send(Err("the drawing is damaged".into())).unwrap();
        previewed(&mut panel.app());
        panel.frame();
        assert!(!panel.shows("Searching…") && !panel.shows(missing));
        assert_eq!(host::fields(&panel.app(), KIND)["xrefs"][0]["checked"], json!(false));
        // A preview that reads the drawing settles it.
        set(&panel.app(), "mergeLayers", json!(true));
        previewed(&mut panel.app());
        panel.frame();
        assert!(panel.shows(missing));
        assert_eq!(host::fields(&panel.app(), KIND)["xrefs"][0]["checked"], json!(true));
    }

    #[test]
    fn references_past_the_dialogs_own_lookups_are_unchecked_until_the_preview() {
        let (host_path, moved, _gone) = missing_reference("many");
        let folder = std::path::Path::new(&host_path).parent().unwrap();
        std::fs::copy(&moved, folder.join("plan.dxf")).unwrap();
        let count = vectorcraft_cad::MAX_XREF_LOOKUPS + 2;
        let blocks: String =
            (0..count).map(|i| format!("  0\nBLOCK\n  2\nRef{i:04}\n 70\n4\n 10\n0\n 20\n0\n  1\nplan.dxf\n  0\nENDBLK\n")).collect();
        let art = "  0\nSECTION\n  2\nENTITIES\n  0\nLINE\n 10\n0\n 20\n0\n 11\n10\n 21\n0\n  0\nENDSEC\n  0\nEOF\n";
        let host_drawing = format!("  0\nSECTION\n  2\nBLOCKS\n{blocks}  0\nENDSEC\n{art}");
        let mut app = host::app();
        io::open_bytes(&mut app, &host_path, host_drawing.as_bytes(), Some(host_path.clone())).unwrap();
        let checked = |app: &VectorcraftApp| -> Vec<bool> {
            let fields = host::fields(app, KIND);
            fields["xrefs"].as_array().unwrap().iter().map(|x| x["checked"].as_bool().unwrap()).collect()
        };
        let before: Vec<bool> = (0..count).map(|i| i < vectorcraft_cad::MAX_XREF_LOOKUPS).collect();
        assert_eq!(checked(&app), before);
        previewed(&mut app);
        // MAX_XREF_FILES caps reads when free memory is unknown.
        assert_eq!(checked(&app), (0..count).map(|i| i < 64).collect::<Vec<_>>());
        #[cfg(not(target_family = "wasm"))]
        {
            // Where the free memory is known, it looks for all of them.
            set(&app, "mergeLayers", json!(true));
            vectorcraft_doc::source::with_free(Some(u64::MAX), None, || previewed(&mut app));
            assert_eq!(checked(&app), vec![true; count]);
        }
    }

    #[test]
    fn references_are_checked_by_name_in_any_case() {
        let row = XrefRow { name: "Plan".into(), path: "plan.dxf".into(), found: None, looked_for: false };
        let read = PreviewReads { files: Vec::new(), checked: HashSet::from(["PLAN".into()]) };
        assert!(row.checked(None, Some(&read)));
    }

    #[test]
    fn a_reference_that_names_no_file_is_checked_until_located() {
        let row = XrefRow { name: "Plan".into(), path: String::new(), found: None, looked_for: false };
        let read = PreviewReads { files: Vec::new(), checked: HashSet::new() };
        for read in [None, Some(&read)] {
            assert!(row.checked(None, read));
            assert!(!row.checked(Some("plan.dxf"), read));
        }
    }

    #[test]
    fn a_located_reference_is_unchecked_until_a_preview_reads_the_drawing() {
        let (host_path, moved, _gone) = missing_reference("located-unchecked");
        let mut app = host::app();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        let checked = |app: &VectorcraftApp| host::fields(app, KIND)["xrefs"][0]["checked"].clone();
        assert_eq!(checked(&app), json!(true), "the dialog looked for the path the drawing names");
        set(&app, "xrefPaths", json!({"Plan": moved}));
        assert_eq!(checked(&app), json!(false));
        assert_eq!(host::fields(&app, KIND)["previewed"], json!(false));
        previewed(&mut app);
        assert_eq!(checked(&app), json!(true));
        assert_eq!(host::fields(&app, KIND)["previewed"], json!(true));
    }

    #[test]
    fn a_refused_place_scale_previews_centered_art_on_the_artboard() {
        let mut app = host::app();
        app.run("file.new", json!({"width": 600, "height": 500})).unwrap();
        let p = json!({"name": "outlined.dxf", "dataBase64": vectorcraft_format::base64_encode(&outlined()), "template": false});
        crate::place::run(&mut app, &p).unwrap();
        set(&app, "center", json!(true));
        set(&app, "fit", json!(true));
        let fitted = previewed(&mut app);
        set(&app, "fit", json!(false));
        set(&app, "scale", json!(1e-6));
        let shown = previewed(&mut app);
        assert!(app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().preview_refused.is_some()));
        assert!(alike(&shown, &fitted), "the art and artboard match the fitted preview");
        let ink = inked(&shown);
        assert!(ink.contains(&true));
        assert!(!ink[..shown.size[0]].contains(&true), "the artboard shows above the art");
    }

    #[test]
    fn a_located_file_stays_shown_while_the_merged_preview_runs() {
        let (host_path, moved, _gone) = missing_reference("merge-shown");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            set(&app, "xrefPaths", json!({"Plan": moved}));
            pump(&mut app, &ctx);
            assert_eq!(jobs.run_all(), 1);
            pump(&mut app, &ctx);
            let found = [("Plan".to_string(), Some(moved.clone()))];
            assert_eq!(shown(&app), found);
            set(&app, "mergeLayers", json!(true));
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 1, "the merged drawing gets a preview of its own");
            assert_eq!(shown(&app), found, "merging layers reads the same files");
            assert_eq!(jobs.run_all(), 1);
            pump(&mut app, &ctx);
            assert_eq!(shown(&app), found);
            // A file gone before the preview reads it shows as not found once that preview is done.
            let moved = std::path::PathBuf::from(&moved);
            let away = moved.with_extension("away");
            std::fs::rename(&moved, &away).unwrap();
            set(&app, "mergeLayers", json!(false));
            pump(&mut app, &ctx);
            assert_eq!(jobs.run_all(), 1);
            pump(&mut app, &ctx);
            assert_eq!(shown(&app), [("Plan".to_string(), None)]);
            std::fs::rename(&away, &moved).unwrap();
            set(&app, "mergeLayers", json!(true));
            pump(&mut app, &ctx);
            assert_eq!(jobs.run_all(), 1);
            pump(&mut app, &ctx);
            assert_eq!(shown(&app), found);
            // A preview that fails drops what the one before it read.
            set(&app, "mergeLayers", json!(false));
            pump(&mut app, &ctx);
            assert_eq!(shown(&app), found);
            let (failed, result) = std::sync::mpsc::channel();
            failed.send(Err("the drawing is damaged".into())).unwrap();
            app.dialogs().unwrap().with(|h| h.get_mut::<DxfImportDialog>().unwrap().pending_preview.as_mut().unwrap().1 = result);
            pump(&mut app, &ctx);
            assert_eq!(shown(&app), [("Plan".to_string(), None)]);
        });
    }

    /// Where files the user opens and places are read off the UI thread, a DWG drawing is converted
    /// on a job: its dialog opens once the conversion is done, not while File › Open or Place runs.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_is_converted_off_the_ui_thread_before_its_dialog_opens() {
        let converted = finish_conversions;
        vectorcraft_engine::dwg::allow_in_process();
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let dir = crate::tests_folder::Folder::new("dxf-import-dwg-background");
        let (plan, bad) = (dir.join("plan.dwg"), dir.join("bad.dwg"));
        std::fs::write(&plan, &dwg).unwrap();
        std::fs::write(&bad, &dwg[..dwg.len() / 3]).unwrap();
        let (plan, bad) = (plan.to_string_lossy().into_owned(), bad.to_string_lossy().into_owned());
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert!(!host::is_open(&app, KIND), "the dialog waits for the conversion");
            assert_eq!(app.opening.converting.len(), 1);
            assert!(crate::opening::long_operation_busy(&app));
            assert_eq!(app.ui.status, "Converting plan.dwg…");
            // Asked for again while it is converted, it is converted once.
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.opening.converting.len(), 1);
            converted(&mut app);
            assert!(app.opening.converting.is_empty() && app.ui.status.is_empty(), "{}", app.ui.status);
            assert_eq!(host::fields(&app, KIND)["mode"], "open");
            // It goes on the recent files once it opens, not while its options are asked.
            assert!(app.ui.recent_files.is_empty());
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.ui.recent_files, std::slice::from_ref(&plan));
            let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
            assert!((w - 100.0 * Unit::Millimeters.points()).abs() < 1e-6, "the model space line at 1:1: {w}");
            // Placed by the user, it is converted first too.
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            assert!(!host::is_open(&app, KIND));
            converted(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
            host::cancel(&app, KIND);
            // A drawing that can't be converted is reported, and doesn't go on the recent files.
            crate::io::open_file(&mut app, &bad, true).unwrap();
            converted(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert!(app.ui.status.starts_with("Couldn't open bad.dwg"), "{}", app.ui.status);
            assert_ne!(app.ui.recent_files.first(), Some(&bad));
        });
    }

    /// A `.dwt` template and a `.dws` standards file are DWG drawings: they are converted off the UI
    /// thread and go through the dialog as a `.dwg` does, and the template opens untitled.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwt_template_and_a_dws_file_open_and_place_as_dwg_drawings() {
        vectorcraft_engine::dwg::allow_in_process();
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let dir = crate::tests_folder::Folder::new("dxf-import-dwt-dws");
        let (template, standards) = (dir.join("plan.dwt"), dir.join("plan.dws"));
        std::fs::write(&template, &dwg).unwrap();
        std::fs::write(&standards, &dwg).unwrap();
        let (template, standards) = (template.to_string_lossy().into_owned(), standards.to_string_lossy().into_owned());
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            crate::io::open_file(&mut app, &template, true).unwrap();
            assert!(!host::is_open(&app, KIND) && app.opening.converting.len() == 1, "the template is converted first");
            finish_conversions(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "open");
            host::confirm(&mut app, KIND).unwrap();
            let st = app.session.doc().unwrap();
            assert!(st.doc.title.starts_with("Untitled"), "a template opens untitled: {}", st.doc.title);
            let w = st.doc.artboards[0].rect.width();
            assert!((w - 100.0 * Unit::Millimeters.points()).abs() < 1e-6, "the model space line at 1:1: {w}");
            crate::io::open_file(&mut app, &standards, true).unwrap();
            assert_eq!(app.opening.converting.len(), 1, "the standards file is converted first");
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.session.doc().unwrap().doc.title, "plan.dws");
            // Placed by the user, each is converted first and asks for its options.
            for path in [&template, &standards] {
                crate::place::run_for_user(&mut app, &json!({ "path": path })).unwrap();
                assert!(!host::is_open(&app, KIND), "{path}");
                finish_conversions(&mut app);
                assert_eq!(host::fields(&app, KIND)["mode"], "place", "{path}");
                host::cancel(&app, KIND);
            }
        });
    }

    /// Waits for the DWG conversions under way to finish, then lets [`crate::opening::poll`] hand
    /// them on.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    fn finish_conversions(app: &mut VectorcraftApp) {
        for c in &mut app.opening.converting {
            let (tx, done) = std::sync::mpsc::channel();
            if let Ok(r) = c.done.recv() {
                let _ = tx.send(r);
            }
            c.done = done;
        }
        crate::opening::poll(app);
    }

    /// `plan.dwg`, the [`drawing`] as a DWG file in a folder of `test`'s own → its path.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    fn dwg_file(test: &str) -> (crate::tests_folder::Folder, String) {
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        let dir = crate::tests_folder::Folder::new(test);
        let plan = dir.join("plan.dwg");
        std::fs::write(&plan, &dwg).unwrap();
        let plan = plan.to_string_lossy().into_owned();
        (dir, plan)
    }

    /// A drawing that another program replaces while it is converted is converted again when it is asked for again, and
    /// opens as it is now. When the new file can't be read or converted, the drawing from before opens, and the file
    /// counts as changed. Cancel in the import options of the new drawing opens neither.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_drawing_replaced_while_it_is_converted_opens_as_it_is_now() {
        vectorcraft_engine::dwg::allow_in_process();
        let wider = String::from_utf8(drawing()).unwrap().replace("\n100\n", "\n200\n");
        let wider = craft_dwg::dxf_to_dwg_as(wider.as_bytes(), "AC1018").unwrap();
        let read = |p: &str| std::fs::read(p).map_err(|e| e.to_string());
        for (change, width) in [("replaced", Some(200.0)), ("canceled", None), ("in use", Some(100.0)), ("no drawing", Some(100.0))] {
            let (_dir, plan) = dwg_file("dxf-import-dwg-replaced");
            crate::opening::tests::with_threads(|| {
                let mut app = host::app();
                app.services.read = Some(Box::new(read));
                io::open_file(&mut app, &plan, true).unwrap();
                std::fs::write(&plan, if change == "no drawing" { &b"AC1018\0\0"[..] } else { &wider }).unwrap();
                // The two files can have the same size. Their times differ also where a file keeps whole seconds.
                crate::tests_folder::settle(&plan);
                if change == "in use" {
                    app.services.read = Some(Box::new(|_: &str| Err("the file is in use".into())));
                }
                let asked = io::open_file(&mut app, &plan, true);
                assert_eq!(asked.err().is_some_and(|e| e.contains("the file is in use")), change == "in use");
                assert_eq!(app.opening.converting.len(), 1, "one conversion is listed");
                finish_conversions(&mut app);
                if change == "no drawing" {
                    let message = crate::dialogs::confirm::open_message(&app).map(|(message, _)| message);
                    assert_eq!(message.as_deref(), Some("Can't open “plan.dwg”."));
                    let message = crate::tests::picks::open_dialogs(&app).pop().unwrap().id;
                    crate::tests::picks::cancel_dialog(&mut app, message);
                    finish_conversions(&mut app);
                }
                assert!(host::is_open(&app, KIND), "{change}: the import options are open");
                let Some(width) = width else {
                    let ctx = app.ui_ctx.clone().unwrap();
                    host::cancel(&app, KIND);
                    crate::dialogs::host::pump(&mut app, &ctx);
                    finish_conversions(&mut app);
                    assert!(!host::is_open(&app, KIND), "the drawing from before is not asked about");
                    assert_eq!((app.session.documents().len(), app.opening.converting.len()), (0, 0));
                    return;
                };
                let noted = app.opening.read_stamps[&(plan.clone(), false)].expect("the stamp of the drawing asked about");
                let now = vectorcraft_engine::SourceFile::stamp_of(&plan).unwrap();
                assert_eq!(noted.differs_from(now), change != "replaced", "{change}: whether the file counts as changed");
                host::confirm(&mut app, KIND).unwrap();
                let w = app.session.doc().unwrap().doc.artboards[0].rect.width();
                assert!((w - width * Unit::Millimeters.points()).abs() < 1e-6, "{change}: {w}");
                // The file can open with other import options, so it is converted for them again.
                app.services.read = Some(Box::new(read));
                io::open_file(&mut app, &plan, true).unwrap();
                assert_eq!((app.session.documents().len(), app.opening.converting.len()), (1, 1), "{change}");
            });
        }
    }

    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_background_dwg_conversion_trims_the_dialog_buffer() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-buffer");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|path: &str| {
                let file = std::fs::read(path).map_err(|e| e.to_string())?;
                let mut bytes = Vec::with_capacity(file.len() * 2);
                bytes.extend_from_slice(&file);
                Ok(bytes)
            }));
            io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.opening.converting.len(), 1);
            finish_conversions(&mut app);
            app.dialogs().unwrap().with(|dialogs| {
                let Held::Bytes(bytes) = &dialogs.get::<DxfImportDialog>().unwrap().file.file else { panic!("the drawing is held in memory") };
                assert!(bytes.capacity() - bytes.len() <= bytes.len() / 8);
            });
        });
    }

    /// While a DWG drawing is converted the idle window keeps coming back to look, so its dialog
    /// opens when the conversion is done without other input.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn the_idle_window_opens_the_dialog_when_the_conversion_is_done() {
        fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> std::time::Duration {
            app.now_override = Some(time);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
                time: Some(time),
                ..Default::default()
            };
            let out = crate::testing::app_frame(app, ctx, raw);
            out.viewport_output.get(&egui::ViewportId::ROOT).map_or(std::time::Duration::MAX, |v| v.repaint_delay)
        }
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-idle");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            let ctx = app.ui_ctx.clone().expect("the test app has a window");
            frame(&mut app, &ctx, 0.0);
            crate::io::open_file(&mut app, &plan, true).unwrap();
            // The conversion's result is held back, so the drawing is still being converted in the frames below.
            let (tx, done) = std::sync::mpsc::channel();
            let result = std::mem::replace(&mut app.opening.converting[0].done, done).recv().unwrap();
            frame(&mut app, &ctx, 1.0);
            let wait = frame(&mut app, &ctx, 2.0);
            assert!(wait <= std::time::Duration::from_millis(100), "{wait:?}: {:?}", ctx.repaint_causes());
            tx.send(result).unwrap();
            frame(&mut app, &ctx, 2.0 + wait.as_secs_f64());
            assert!(host::is_open(&app, KIND), "the dialog opens in the next frame");
        });
    }

    /// The progress window shows a DWG drawing being converted: Cancel drops it, so its dialog
    /// never opens, and Continue in Background leaves it converting in the status bar only.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_conversion_can_be_cancelled_or_continued_in_the_background() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-cancel");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            assert!(!crate::menus::enabled(&app, "file.cancelOpen"));
            crate::io::open_file(&mut app, &plan, true).unwrap();
            let (tx, done) = std::sync::mpsc::channel();
            let result = std::mem::replace(&mut app.opening.converting[0].done, done).recv().unwrap();
            assert!(crate::menus::enabled(&app, "file.cancelOpen") && crate::menus::enabled(&app, "file.openInBackground"));
            assert!(crate::opening::shown(&mut app).is_some_and(|s| s.title.contains("plan.dwg")));
            assert_eq!(app.run("file.cancelOpen", json!({})).unwrap()["cancelled"], 1);
            assert!(app.opening.converting.is_empty() && app.ui.status.is_empty(), "{}", app.ui.status);
            assert!(!crate::menus::enabled(&app, "file.cancelOpen"));
            assert!(tx.send(result).is_err(), "nothing waits for the result");
            crate::opening::poll(&mut app);
            assert!(!host::is_open(&app, KIND));
            // Continue in Background.
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.run("file.openInBackground", json!({})).unwrap()["hidden"], 1);
            assert!(crate::opening::shown(&mut app).is_none() && !crate::menus::enabled(&app, "file.openInBackground"));
            assert_eq!(app.ui.status, "Converting plan.dwg…");
            // The status bar counts it as work, so another message shows beside it.
            app.status("Another message");
            let shown = crate::testing::background::status_bar_texts(&mut app);
            assert!(["Converting plan.dwg", "Another message"].iter().all(|text| shown.iter().any(|t| t.starts_with(text))), "{shown:?}");
            finish_conversions(&mut app);
            assert!(host::is_open(&app, KIND));
        });
    }

    /// File › Open of a DWG drawing being converted for Place converts it for opening too.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_being_placed_can_also_be_opened() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-place-open");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert_eq!(app.opening.converting.len(), 2);
            finish_conversions(&mut app);
        });
    }

    /// Import PDF's Cancel Opening drops a DWG drawing being converted to open, which has not asked
    /// for its options yet, and leaves one being placed.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn dropping_the_unanswered_files_keeps_a_dwg_drawing_being_placed() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-unanswered");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            crate::io::open_file(&mut app, &plan, true).unwrap();
            assert!(crate::opening::files_wait(&app), "Import PDF shows Cancel Opening for the drawing being opened");
            assert_eq!(crate::opening::cancel_unanswered(&mut app), 1);
            assert!(!crate::opening::files_wait(&app), "but not for the one being placed");
            let opens: Vec<bool> = app.opening.converting.iter().map(crate::opening::Converting::opens).collect();
            assert_eq!(opens, [false], "only the drawing being placed is left");
            finish_conversions(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
        });
    }

    /// A DWG drawing that a request of automation opens asks for its import options while the notice about an update is
    /// open. One that a person picks for a request, and one whose import options a person confirms, wait until the notice
    /// closes.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_converted_drawing_of_automation_asks_beside_the_update_notice() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-notice");
        crate::opening::tests::with_threads(|| {
            for by_request in [true, false] {
                let mut app = host::app();
                let drawing = Held::OnDisk(Arc::new(OpenFile::open(std::path::Path::new(&plan)).unwrap()));
                let open = |app: &mut VectorcraftApp| {
                    assert!(convert_in_background(app, &plan, &drawing, (Some(plan.clone()), ReadOrigin::default()), None));
                };
                crate::updates_ui::show_prompt_for_test(&app);
                if by_request {
                    app.with_request_origin(open).unwrap();
                } else {
                    file_asks::as_automated(&mut app, true, open);
                }
                finish_conversions(&mut app);
                assert_eq!(host::is_open(&app, KIND), by_request);
                if by_request {
                    set(&app, "fit", json!(true));
                    host::confirm(&mut app, KIND).unwrap();
                    assert_eq!(app.opening.pending.len(), 1);
                    crate::opening::tests::open_ready(&mut app);
                    assert!(app.session.documents().is_empty(), "the confirmed drawing waits");
                }
                crate::updates_ui::close_dialogs_for_test(&mut app);
                crate::opening::poll(&mut app);
                let (opened, asks) = (app.session.documents().len(), host::is_open(&app, KIND));
                assert_eq!((opened, asks), if by_request { (1, false) } else { (0, true) });
            }
        });
    }

    /// A DWG drawing that an automation request places asks for its import options after the update notice closes.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_drawing_placed_by_automation_waits_for_the_update_notice() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-place-notice");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            app.run("file.new", json!({})).unwrap();
            app.session.set_active(0);
            crate::updates_ui::show_prompt_for_test(&app);
            app.with_request_origin(|app| crate::place::run_for_user(app, &json!({ "path": plan }))).unwrap().unwrap();
            app.session.set_active(1);

            finish_conversions(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert_eq!(app.session.active_index(), Some(1));
            assert_eq!(app.opening.converting.len(), 1);

            crate::updates_ui::close_dialogs_for_test(&mut app);
            crate::opening::poll(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
        });
    }

    /// A DWG drawing whose conversion ends while DXF Import Options asks about another file leaves
    /// that dialog open, and asks after the files that wait for it.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_converted_drawing_asks_after_the_files_that_wait() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-waits");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            for path in ["/art/first.dxf", "/art/second.dxf"] {
                io::open_bytes(&mut app, path, &drawing(), Some(path.to_string())).unwrap();
            }
            io::open_file(&mut app, &plan, true).unwrap();
            finish_conversions(&mut app);
            let asked = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().and_then(|d| d.path.clone()));
            for path in ["/art/first.dxf", "/art/second.dxf", plan.as_str()] {
                assert_eq!(asked(&app).as_deref(), Some(path));
                host::cancel(&app, KIND);
                super::super::import_opens::open_next(&mut app);
                crate::opening::poll(&mut app);
            }
            assert_eq!(asked(&app), None);
            assert!(!crate::opening::files_wait(&app));
        });
    }

    /// A DWG drawing placed through its dialog is the drawing the dialog previewed: a file written
    /// over it on disk while the dialog is open is not placed.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn ok_places_the_drawing_the_dialog_previewed() {
        fn placed_size(app: &mut VectorcraftApp) -> (f64, f64) {
            while !app.placing.pending.is_empty() {
                crate::placing::wait(app);
                crate::placing::poll(app);
            }
            let st = app.session.doc().unwrap();
            let mut out: Option<craft_geom::Rect> = None;
            st.doc.node(st.selection.objects[0]).unwrap().walk(&mut |c| {
                if let Some(b) = c.path_data().and_then(craft_geom::PathData::bounds) {
                    out = Some(out.map_or(b, |o| o.union(b)));
                }
            });
            let r = out.unwrap();
            (r.width(), r.height())
        }
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-previewed");
        let flatter = String::from_utf8(drawing()).unwrap().replace(" 21\n50\n", " 21\n10\n");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            let previewed = placed_size(&mut app);
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
            std::fs::write(&plan, craft_dwg::dxf_to_dwg_as(flatter.as_bytes(), "AC1018").unwrap()).unwrap();
            let before = app.session.doc().unwrap().selection.objects.clone();
            host::confirm(&mut app, KIND).unwrap();
            let size = placed_size(&mut app);
            assert_ne!(app.session.doc().unwrap().selection.objects, before, "OK places a new object");
            assert_eq!(size, previewed, "OK places the drawing the dialog opened on");
            assert!(app.placing.bytes_next.is_none());
            // Placed again, the file as it is on disk now is read.
            let before = app.session.doc().unwrap().selection.objects.clone();
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "showImportOptions": false })).unwrap();
            let size = placed_size(&mut app);
            assert_ne!(app.session.doc().unwrap().selection.objects, before, "the place adds a new object");
            assert_ne!(size, previewed, "a later place reads the new file");
        });
    }

    /// A drawing larger than the dialog holds in memory opens and is placed from disk through its dialog, and is
    /// never read whole. One that changes while its dialog is open is not placed.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_large_drawing_opens_and_is_placed_from_disk() {
        let dir = crate::tests_folder::Folder::new("dxf-import-large");
        // The reader stops at the end-of-file marker, before the lines that make the file large.
        let mut large = drawing();
        large.resize(MAX_HELD as usize + 1, b'\n');
        let path = dir.join("plan.dxf");
        std::fs::write(&path, &large).unwrap();
        let plan = path.to_string_lossy().into_owned();
        let changed = vectorcraft_doc::source::SourceError::Changed.to_string();
        crate::opening::tests::with_threads(|| {
            for background in [false, true] {
                let mut app = host::app();
                app.services.read = Some(Box::new(|_| panic!("the drawing is read in parts")));
                app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
                io::open_file(&mut app, &plan, background).unwrap();
                assert_eq!(
                    app.opening.converting.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
                    ["Opening plan.dxf"].repeat(background.into())
                );
                finish_conversions(&mut app);
                assert_eq!(host::fields(&app, KIND)["mode"], "open");
                // OK waits for the preview of a large drawing.
                let ctx = app.ui_ctx.clone().unwrap();
                pump(&mut app, &ctx);
                finish_preview(&app).unwrap();
                pump(&mut app, &ctx);
                host::confirm(&mut app, KIND).unwrap();
                assert_eq!(app.opening.pending.len(), usize::from(background), "read off the UI thread when it was asked for there");
                crate::opening::wait_read(&mut app);
                crate::opening::poll(&mut app);
                assert!(app.session.doc().unwrap().doc.node_count() > 1);

                app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
                let empty = app.session.doc().unwrap().doc.node_count();
                let place = |app: &mut VectorcraftApp| match background {
                    true => crate::place::run_for_user(app, &json!({ "path": plan })),
                    false => app.run("file.place", json!({ "path": plan })),
                };
                place(&mut app).unwrap();
                finish_conversions(&mut app);
                assert_eq!(host::fields(&app, KIND)["mode"], "place");
                host::confirm(&mut app, KIND).unwrap();
                while !app.placing.pending.is_empty() {
                    crate::placing::wait(&mut app);
                    crate::placing::poll(&mut app);
                }
                let placed = app.session.doc().unwrap().doc.node_count();
                assert!(placed > empty);

                place(&mut app).unwrap();
                finish_conversions(&mut app);
                std::fs::write(&path, drawing()).unwrap();
                let refused = host::confirm(&mut app, KIND).err();
                while !app.placing.pending.is_empty() {
                    crate::placing::wait(&mut app);
                    crate::placing::poll(&mut app);
                }
                assert!(refused.unwrap_or_else(|| app.ui.status.clone()).contains(&changed), "{}", app.ui.status);
                assert_eq!(app.session.doc().unwrap().doc.node_count(), placed);
                std::fs::write(&path, &large).unwrap();
            }
        });
    }

    /// Continue in Background while a large drawing is read for its options holds for the read that OK starts,
    /// to open the drawing and to place it.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn continue_in_background_holds_for_the_read_that_ok_starts() {
        let dir = crate::tests_folder::Folder::new("dxf-import-large-hidden");
        let mut large = drawing();
        large.resize(MAX_HELD as usize + 1, b'\n');
        let path = dir.join("plan.dxf");
        std::fs::write(&path, &large).unwrap();
        let plan = path.to_string_lossy().into_owned();
        crate::opening::tests::with_threads(|| {
            for hidden in [false, true] {
                let mut app = host::app();
                app.services.read = Some(Box::new(|_| panic!("the drawing is read in parts")));
                app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
                let read_options = |app: &mut VectorcraftApp| {
                    assert!(crate::opening::any_shown(app));
                    if hidden {
                        assert_eq!(app.run("file.openInBackground", json!({})).unwrap()["hidden"], 1);
                    }
                    finish_conversions(app);
                    let ctx = app.ui_ctx.clone().unwrap();
                    pump(app, &ctx);
                    finish_preview(app).unwrap();
                    pump(app, &ctx);
                    host::confirm(app, KIND).unwrap();
                };
                io::open_file(&mut app, &plan, true).unwrap();
                read_options(&mut app);
                assert_eq!(app.opening.pending.iter().map(|p| p.hidden).collect::<Vec<_>>(), [hidden]);
                assert_eq!(crate::opening::any_shown(&app), !hidden);
                crate::opening::wait_read(&mut app);
                crate::opening::poll(&mut app);

                crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
                read_options(&mut app);
                assert_eq!(app.placing.pending.iter().map(|p| p.hidden).collect::<Vec<_>>(), [hidden]);
                assert_eq!(crate::placing::any_shown(&app), !hidden);
                assert!(!app.placing.hidden_next);
                while !app.placing.pending.is_empty() {
                    crate::placing::wait(&mut app);
                    crate::placing::poll(&mut app);
                }
            }
        });
    }

    /// A scale that the preview refused keeps the dialog of a large drawing open too, though OK would read the
    /// drawing off the UI thread. A scale that fits opens it.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_refused_scale_keeps_the_dialog_of_a_large_drawing_open() {
        let dir = crate::tests_folder::Folder::new("dxf-import-large-refused");
        let mut large = outlined();
        large.resize(MAX_HELD as usize + 1, b'\n');
        let path = dir.join("plan.dxf");
        std::fs::write(&path, &large).unwrap();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
            io::open_file(&mut app, &path.to_string_lossy(), true).unwrap();
            finish_conversions(&mut app);
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            set(&app, "fit", json!(false));
            set(&app, "scale", json!(1e-6));
            let run_preview = |app: &mut VectorcraftApp| {
                pump(app, &ctx);
                let run = jobs.clone();
                std::thread::spawn(move || run.run_all()).join().unwrap();
                finish_preview(app).unwrap();
                pump(app, &ctx);
            };
            run_preview(&mut app);
            let refused = app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().shown_refusal()).unwrap();
            assert_eq!(host::confirm(&mut app, KIND), Err(refused));
            assert!(host::is_open(&app, KIND) && app.opening.pending.is_empty(), "nothing is read");

            // OK waits for the preview of the new scale.
            set(&app, "scale", json!(1.0));
            run_preview(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.opening.pending.len(), 1);
            jobs.run_all();
            crate::opening::wait_read(&mut app);
            crate::opening::poll(&mut app);
            assert_eq!(app.session.documents().len(), 1);
        });
    }

    /// OK given to a large drawing with a layout it lacks waits for the preview, which keeps the options open.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_missing_layout_keeps_the_dialog_of_a_large_drawing_open() {
        let dir = crate::tests_folder::Folder::new("dxf-import-large-layout");
        let mut large = outlined();
        large.resize(MAX_HELD as usize + 1, b'\n');
        let path = dir.join("plan.dxf");
        std::fs::write(&path, &large).unwrap();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
            io::open_file(&mut app, &path.to_string_lossy(), true).unwrap();
            finish_conversions(&mut app);
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            set(&app, "fit", json!(true));
            set(&app, "layout", json!("No such layout"));
            pump(&mut app, &ctx);
            let windows = app.dialogs().unwrap();
            let id = host::open_dialog(&app, KIND).unwrap().id;
            windows.with(|h| h.confirm_by_id(&ctx, id));
            super::super::host::pump(&mut app, &ctx);
            assert_eq!(windows.with(|h| h.held_state(id)), Some(HeldOk::Waiting));
            let preview = jobs.clone();
            std::thread::spawn(move || preview.run_all()).join().unwrap();
            finish_preview(&app);
            pump(&mut app, &ctx);
            super::super::host::pump(&mut app, &ctx);
            let refused = preview_refusal(&app).unwrap();
            assert!(refused.contains("`No such layout`"), "{refused}");
            assert_eq!(host::confirm(&mut app, KIND), Err(refused));
            assert!(host::is_open(&app, KIND) && app.opening.pending.is_empty(), "nothing is read");
            // A layout the drawing has opens without a wait, in any case and with spaces around it.
            set(&app, "layout", json!(" model "));
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.opening.pending.len(), 1);
            jobs.run_all();
            crate::opening::wait_read(&mut app);
            crate::opening::poll(&mut app);
            assert_eq!(app.session.documents().len(), 1);
        });
    }

    /// OK given to a large drawing before its preview is there waits for it, so a refused scale keeps the
    /// options open.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn ok_waits_for_the_preview_of_a_large_drawing() {
        let dir = crate::tests_folder::Folder::new("dxf-import-large-waits");
        let mut large = outlined();
        large.resize(MAX_HELD as usize + 1, b'\n');
        let path = dir.join("plan.dxf");
        std::fs::write(&path, &large).unwrap();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
            io::open_file(&mut app, &path.to_string_lossy(), true).unwrap();
            finish_conversions(&mut app);
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            set(&app, "fit", json!(false));
            set(&app, "scale", json!(1e-6));
            pump(&mut app, &ctx);
            let windows = app.dialogs().unwrap();
            let id = host::open_dialog(&app, KIND).unwrap().id;
            windows.with(|h| h.confirm_by_id(&ctx, id));
            super::super::host::pump(&mut app, &ctx);
            assert_eq!(windows.with(|h| h.held_state(id)), Some(HeldOk::Waiting));
            std::thread::spawn(move || jobs.run_all()).join().unwrap();
            finish_preview(&app);
            pump(&mut app, &ctx);
            super::super::host::pump(&mut app, &ctx);
            let state = windows.with(|h| h.held_state(id));
            assert!(matches!(state, Some(HeldOk::Refused(_))), "{state:?}");
            assert!(host::is_open(&app, KIND) && app.opening.pending.is_empty(), "nothing is read");
        });
    }

    /// An external reference that changed at the same path since the preview refused the scale is read again
    /// when OK opens a large drawing.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_refused_scale_does_not_outlast_a_changed_reference() {
        let (host_path, moved, _gone) = missing_reference("large-refused");
        let mut large = std::fs::read(&host_path).unwrap();
        large.resize(MAX_HELD as usize + 1, b'\n');
        std::fs::write(&host_path, &large).unwrap();
        let line = |end: &str| format!("  0\nSECTION\n  2\nENTITIES\n  0\nLINE\n  8\n0\n 10\n0\n 20\n0\n 11\n{end}\n 21\n5\n  0\nENDSEC\n  0\nEOF\n");
        std::fs::write(&moved, line("10000000")).unwrap();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
            io::open_file(&mut app, &host_path, true).unwrap();
            finish_conversions(&mut app);
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            set(&app, "xrefPaths", json!({"Plan": moved}));
            set(&app, "fit", json!(false));
            pump(&mut app, &ctx);
            let run = jobs.clone();
            std::thread::spawn(move || run.run_all()).join().unwrap();
            finish_preview(&app);
            pump(&mut app, &ctx);
            let refused = app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().shown_refusal());
            let refused = refused.expect("the reference is too long for the canvas");
            let error = host::confirm(&mut app, KIND).unwrap_err();
            assert!(error.contains(&refused), "{error}");
            assert!(host::is_open(&app, KIND) && app.opening.pending.is_empty(), "the options stay while it is unchanged");

            std::fs::write(&moved, line("50")).unwrap();
            assert_eq!(host::confirm(&mut app, KIND), Ok(()));
            assert_eq!((app.session.documents().len(), app.opening.pending.len()), (1, 0));
        });
    }

    /// Closing the dialog, and choices that change, cancel the import that a preview runs.
    #[test]
    fn a_preview_that_nothing_waits_for_is_canceled() {
        let mut app = host::app();
        let ctx = app.ui_ctx.clone().unwrap();
        let jobs = preview_jobs(&mut app);
        let token =
            |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().pending_preview.as_ref().unwrap().2.0.clone());
        crate::opening::tests::with_threads(|| {
            io::open_bytes(&mut app, "plan.dxf", &drawing(), None).unwrap();
            pump(&mut app, &ctx);
            let first = token(&app);
            set(&app, "mergeLayers", json!(true));
            pump(&mut app, &ctx);
            assert!(first.is_cancelled());
            // The preview of the choices now waits beside it, and closing the dialog cancels that one.
            assert_eq!(jobs.waiting(), 2);
            let second = token(&app);
            assert!(!second.is_cancelled());
            host::cancel(&app, KIND);
            assert!(second.is_cancelled());
        });
    }

    /// A request's OK places no drawing converted off the UI thread that was read outside the read
    /// root, also once its path leads inside it. A person's OK places it.
    #[cfg(all(unix, not(all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_confined_ok_places_no_converted_drawing_read_outside_the_root() {
        vectorcraft_engine::dwg::allow_in_process();
        let (dir, plan) = dwg_file("dxf-import-dwg-moved-path");
        let inside = dir.join("in");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::copy(&plan, inside.join("own.dwg")).unwrap();
        let linked = inside.join("plan.dwg");
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&inside], &[]).unwrap().unwrap();
        crate::opening::tests::with_threads(|| {
            std::os::unix::fs::symlink(&plan, &linked).unwrap();
            let mut app = host::app();
            app.services.open_reader = Some(Box::new(crate::testing::open_file));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": linked.to_string_lossy() })).unwrap();
            assert_eq!(app.opening.converting.len(), 1);
            finish_conversions(&mut app);
            std::fs::remove_file(&linked).unwrap();
            std::os::unix::fs::symlink(inside.join("own.dwg"), &linked).unwrap();
            let e = vectorcraft_engine::file_access::confine(Some(&roots), || host::confirm(&mut app, KIND)).unwrap_err();
            assert!(e.contains("outside the read root"), "{e}");
            assert!(app.placing.pending.is_empty(), "nothing is read for the place");
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.placing.pending.len(), 1, "a person's OK places the drawing");
            crate::placing::wait(&mut app);
            crate::placing::poll(&mut app);
            assert_eq!(app.session.doc().unwrap().selection.objects.len(), 1);
        });
    }

    /// A DWG drawing converted off the UI thread and placed keeps its conversion until the place
    /// read off the UI thread is done.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_conversion_is_kept_for_the_pending_read() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-pending-hold");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            assert!(app.placing.pending.first().is_some_and(crate::placing::Pending::holds_conversion));
            assert!(app.placing.keep_next.is_none());
            while !app.placing.pending.is_empty() {
                crate::placing::wait(&mut app);
                crate::placing::poll(&mut app);
            }
        });
    }

    /// A DWG drawing placed while it is converted goes in the document it was placed in, which
    /// becomes the active one again, on the layer that was current when Place started and, with
    /// `replace`, in place of the object selected then; it is not placed when that document was
    /// closed or reverted meanwhile, and the status bar says why.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_placed_while_converted_goes_in_its_own_document() {
        fn undo_steps(app: &VectorcraftApp, uid: u64) -> usize {
            app.session.documents().iter().find(|st| st.uid == uid).map_or(0, |st| st.history.undo.len())
        }
        fn placed(app: &mut VectorcraftApp) {
            while !app.placing.pending.is_empty() {
                crate::placing::wait(app);
                crate::placing::poll(app);
            }
        }
        vectorcraft_engine::dwg::allow_in_process();
        let (dir, plan) = dwg_file("dxf-import-dwg-place-doc");
        let saved = dir.join("saved.vectorcraft").to_string_lossy().into_owned();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let first = app.session.doc().unwrap().uid;
            let bottom = app.session.doc().unwrap().active_layer;
            let ink = vectorcraft_doc::NodeId(app.run("layer.new", json!({})).unwrap()["id"].as_u64().unwrap());
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            // The user makes another layer current, then another document.
            app.session.doc_mut().unwrap().active_layer = bottom;
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let other = app.session.doc().unwrap().uid;
            let (before, other_before) = (undo_steps(&app, first), undo_steps(&app, other));
            finish_conversions(&mut app);
            assert_eq!(app.session.doc().unwrap().uid, first, "the document it was placed in is active again");
            assert_eq!(host::fields(&app, KIND)["mode"], "place");
            host::confirm(&mut app, KIND).unwrap();
            placed(&mut app);
            assert_eq!((undo_steps(&app, first), undo_steps(&app, other)), (before + 1, other_before));
            let st = app.session.doc().unwrap();
            assert_eq!(st.doc.parent_of(st.selection.objects[0]), Some(ink), "on the layer current when Place started");
            assert_eq!(st.active_layer, bottom, "the layer the user made current stays current");
            // Replace: the object selected when Place started is replaced, not the one selected since.
            let rect = |app: &mut VectorcraftApp, x: f64| {
                app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap();
                app.session.doc().unwrap().selection.objects[0]
            };
            let replaced = rect(&mut app, 10.0);
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            // Meanwhile the user draws on another layer, which stays current.
            app.session.doc_mut().unwrap().active_layer = Some(ink);
            let selected_since = rect(&mut app, 50.0);
            finish_conversions(&mut app);
            host::confirm(&mut app, KIND).unwrap();
            placed(&mut app);
            let st = app.session.doc().unwrap();
            assert!(st.doc.node(replaced).is_none() && st.doc.node(selected_since).is_some(), "{}", app.ui.status);
            assert_eq!(st.active_layer, Some(ink), "the layer the user made current stays current");
            // A selection Replace can't swap is refused at once, and nothing is converted.
            app.run("select.all", json!({})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            assert!(app.opening.converting.is_empty());
            assert!(app.ui.status.contains("select the one object to replace"), "{}", app.ui.status);
            // A Replace that fails keeps the selection the user made since Place started.
            let replaced = rect(&mut app, 90.0);
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            let selected_since = rect(&mut app, 130.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let undo = undo_steps(&app, first);
            let _ = host::confirm(&mut app, KIND);
            placed(&mut app);
            assert!(app.ui.status.contains("no layout"), "{}", app.ui.status);
            let st = app.session.doc().unwrap();
            assert!(st.doc.node(replaced).is_some(), "the object is not replaced");
            assert_eq!(st.selection.objects, vec![selected_since], "the selection made since Place started is kept");
            assert_eq!(undo_steps(&app, first), undo);
            host::cancel(&app, KIND);
            // A selection made while the drawing is read is kept too.
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            rect(&mut app, 170.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let _ = host::confirm(&mut app, KIND);
            app.run("select.set", json!({ "ids": [selected_since.0] })).unwrap();
            placed(&mut app);
            assert_eq!(app.session.doc().unwrap().selection.objects, vec![selected_since], "the selection made since OK is kept");
            host::cancel(&app, KIND);
            // Selecting the replacement target again after OK keeps that selection on failure.
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            rect(&mut app, 210.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let _ = host::confirm(&mut app, KIND);
            app.run("select.set", json!({ "ids": [replaced.0] })).unwrap();
            placed(&mut app);
            assert_eq!(app.session.doc().unwrap().selection.objects, vec![replaced], "the target selected again since OK is kept");
            host::cancel(&app, KIND);
            // Cancel restores the source document's selection while another document stays active.
            crate::place::run_for_user(&mut app, &json!({ "path": plan, "replace": true })).unwrap();
            let selected_since = rect(&mut app, 250.0);
            finish_conversions(&mut app);
            set(&app, "layout", json!("No such layout"));
            let _ = host::confirm(&mut app, KIND);
            let other_index = app.session.documents().iter().position(|st| st.uid == other).unwrap();
            let undo = undo_steps(&app, first);
            app.session.set_active(other_index);
            let other_selection = app.session.doc().unwrap().selection.clone();
            assert_eq!(crate::placing::cancel_all(&mut app)["cancelled"], 1);
            assert_eq!(app.session.doc().unwrap().uid, other);
            assert_eq!(app.session.doc().unwrap().selection, other_selection);
            let st = app.session.documents().iter().find(|st| st.uid == first).unwrap();
            assert_eq!(st.selection.objects, vec![selected_since], "Cancel restores the background document's selection");
            assert_eq!(st.history.undo.len(), undo);
            host::cancel(&app, KIND);
            let first_index = app.session.documents().iter().position(|st| st.uid == first).unwrap();
            app.session.set_active(first_index);
            // Closed meanwhile.
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            app.session.execute("file.close", &json!({})).unwrap();
            let other_before = undo_steps(&app, other);
            finish_conversions(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert_eq!(app.ui.status, "Couldn't place plan.dwg: the document it was placed in was closed");
            assert_eq!(undo_steps(&app, other), other_before);
            // Reverted meanwhile.
            app.run("file.saveAs", json!({ "path": saved })).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            app.run("file.revert", json!({"confirmed": true})).unwrap();
            let reverted = undo_steps(&app, other);
            finish_conversions(&mut app);
            assert!(!host::is_open(&app, KIND));
            assert_eq!(app.ui.status, "Couldn't place plan.dwg: the document it was placed in was reverted");
            assert_eq!(undo_steps(&app, other), reverted);
        });
    }

    /// Switching documents while the import dialog is open leaves both documents unchanged.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_dwg_drawing_cannot_be_placed_after_switching_documents_in_its_dialog() {
        vectorcraft_engine::dwg::allow_in_process();
        let (_dir, plan) = dwg_file("dxf-import-dwg-place-dialog-switch");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let first = app.session.doc().unwrap().uid;
            let before = app.session.doc().unwrap().history.undo.len();
            crate::place::run_for_user(&mut app, &json!({ "path": plan })).unwrap();
            finish_conversions(&mut app);
            assert!(host::is_open(&app, KIND));
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let other_before = app.session.doc().unwrap().history.undo.len();
            let error = host::confirm(&mut app, KIND).unwrap_err();
            assert!(error.contains("not the active document"), "{error}");
            assert_eq!(app.session.doc().unwrap().history.undo.len(), other_before);
            let first = app.session.documents().iter().find(|st| st.uid == first).unwrap();
            assert_eq!(first.history.undo.len(), before);
        });
    }

    fn preview_jobs(app: &mut VectorcraftApp) -> Arc<craft::host::ManualJobs> {
        let jobs = Arc::new(craft::host::ManualJobs::new());
        app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
        jobs
    }

    /// Waits for the preview import and leaves its result for the pump.
    fn finish_preview(app: &VectorcraftApp) -> Option<vectorcraft_doc::Document> {
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get_mut::<DxfImportDialog>().unwrap();
            let (_, pending, _) = dialog.pending_preview.as_mut().unwrap();
            let imported = pending.recv().unwrap();
            let (sender, done) = std::sync::mpsc::channel();
            sender.send(imported.clone()).unwrap();
            *pending = done;
            imported.ok().map(|(r, ..)| r.document)
        })
    }

    /// Without threads the preview imports on the UI thread, keeps the referenced DWG conversion for
    /// OK, and shows the file it read for a reference that was not found.
    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn a_preview_on_the_ui_thread_keeps_conversions_and_shows_the_files_it_read() {
        vectorcraft_engine::dwg::allow_in_process();
        let (host_path, moved, _gone) = missing_reference("preview-ui-thread");
        std::fs::write(&moved, craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap()).unwrap();
        let mut app = host::app();
        let ctx = app.ui_ctx.clone().unwrap();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        assert_eq!(host::fields(&app, KIND)["xrefs"][0]["found"], Value::Null);
        set(&app, "xrefPaths", json!({"Plan": moved}));
        pump(&mut app, &ctx);
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get::<DxfImportDialog>().unwrap();
            assert!(dialog.pending_preview.is_none(), "the import ran on the UI thread");
            assert_eq!(dialog.xref_held.len(), 1, "the dialog keeps the preview's DWG conversion");
        });
        let read = std::path::absolute(&moved).unwrap();
        assert_eq!(host::fields(&app, KIND)["xrefs"][0]["found"], json!(read.to_string_lossy()));
        // Once the file is no longer given, the next preview reads none.
        set(&app, "xrefPaths", json!({}));
        pump(&mut app, &ctx);
        assert_eq!(host::fields(&app, KIND)["xrefs"][0]["found"], Value::Null);
    }

    #[test]
    fn a_stale_preview_that_ended_is_let_go_while_the_current_one_runs() {
        let (host_path, _moved, _gone) = missing_reference("stale-release");
        let mut app = host::app();
        let ctx = app.ui_ctx.clone().unwrap();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        // The current choices' preview is still running, and a stale one has ended.
        let (_running, pending) = std::sync::mpsc::channel();
        let (ended, stale) = std::sync::mpsc::channel();
        ended.send(Err("the drawing is damaged".into())).unwrap();
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get_mut::<DxfImportDialog>().unwrap();
            let wanted = dialog.wanted_preview().unwrap();
            dialog.pending_preview = Some((wanted, pending, CancelOnDrop(CancelToken::new())));
            dialog.stale_previews.push(stale);
        });
        pump(&mut app, &ctx);
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get::<DxfImportDialog>().unwrap();
            assert!(dialog.stale_previews.is_empty(), "the ended stale preview's result is dropped");
            assert!(dialog.pending_preview.is_some(), "the current preview keeps running");
        });
    }

    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn referenced_drawings_are_imported_on_the_preview_job() {
        vectorcraft_engine::dwg::allow_in_process();
        let (host_path, moved, _gone) = missing_reference("preview-job");
        let dwg = craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap();
        std::fs::remove_file(&moved).unwrap();
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            set(&app, "xrefPaths", json!({"Plan": moved}));
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 1, "the preview import waits off the UI thread");
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 1, "another pump does not duplicate the import");
            // Only the job can read this drawing, which was absent during the UI pump.
            std::fs::write(&moved, dwg).unwrap();
            std::thread::spawn(move || assert_eq!(jobs.run_all(), 1)).join().unwrap();
            let document = finish_preview(&app).unwrap();
            assert_eq!(document.symbols.len(), 1, "the job loaded and converted the referenced drawing");
            let expected = document_picture(&mut app, &ctx, document);
            pump(&mut app, &ctx);
            app.dialogs().unwrap().with(|h| {
                let dialog = h.get::<DxfImportDialog>().unwrap();
                let (_, image) = dialog.preview.as_ref().unwrap();
                assert_eq!(image.as_ref(), expected.as_ref(), "the loaded reference is rendered");
                assert!(dialog.wanted_preview().is_none());
            });
        });
    }

    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn ok_keeps_the_preview_jobs_referenced_conversions() {
        vectorcraft_engine::dwg::allow_in_process();
        for (format, held_count) in [("dwg", 1), ("dxf", 0)] {
            for placing in [false, true] {
                let mode = if placing { "place" } else { "open" };
                let (host_path, moved, _gone) = missing_reference(&format!("preview-holds-{format}-{mode}"));
                if format == "dwg" {
                    std::fs::write(&moved, craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap()).unwrap();
                }
                crate::opening::tests::with_threads(|| {
                    let mut app = host::app();
                    let jobs = preview_jobs(&mut app);
                    let ctx = app.ui_ctx.clone().unwrap();
                    let bytes = std::fs::read(&host_path).unwrap();
                    if placing {
                        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
                        crate::place::run(
                            &mut app,
                            &json!({"name": "host.dxf", "dataBase64": vectorcraft_format::base64_encode(&bytes), "template": false}),
                        )
                        .unwrap();
                    } else {
                        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
                    }
                    set(&app, "xrefPaths", json!({"Plan": moved}));
                    pump(&mut app, &ctx);
                    let preview_jobs = jobs.clone();
                    std::thread::spawn(move || assert_eq!(preview_jobs.run_all(), 1)).join().unwrap();
                    assert_eq!(finish_preview(&app).unwrap().symbols.len(), 1);
                    pump(&mut app, &ctx);
                    app.dialogs().unwrap().with(|h| {
                        let dialog = h.get::<DxfImportDialog>().unwrap();
                        assert_eq!(dialog.xref_held.len(), held_count, "the dialog keeps the preview's {format} conversion");
                        assert!(dialog.pending_preview.is_none());
                        assert!(dialog.wanted_preview().is_none());
                    });
                    host::confirm(&mut app, KIND).unwrap();
                    assert!(!host::is_open(&app, KIND));
                    assert!(app.placing.keep_next.is_none());
                    if placing {
                        // The closed dialog's holds stay with the pending read.
                        assert_eq!(app.placing.pending.len(), 1);
                        let pending = app.placing.pending.first().unwrap();
                        assert_eq!(pending.held_reference_count(), held_count, "Place keeps the preview's {format} conversion");
                        assert_eq!(pending.holds_conversion(), held_count > 0);
                        assert_eq!(jobs.run_all(), 1);
                        assert_eq!(app.placing.pending.first().unwrap().held_reference_count(), held_count);
                        crate::placing::poll(&mut app);
                        assert!(app.placing.pending.is_empty());
                    }
                    assert!(app.session.doc().unwrap().doc.symbols.iter().any(|s| s.name == "Plan"));
                });
            }
        }
    }

    /// The references the dialog shows as found, by name, as [`shown_file`] gives them.
    fn shown(app: &VectorcraftApp) -> Vec<(String, Option<String>)> {
        app.dialogs().unwrap().with(|h| {
            let d = h.get::<DxfImportDialog>().unwrap();
            d.xrefs
                .iter()
                .map(|x| (x.name.clone(), shown_file(x, d.choices.located(&x.name), d.read_now().map(Arc::as_ref)).map(str::to_string)))
                .collect()
        })
    }

    #[test]
    fn previews_read_references_in_the_scope_the_dialog_opened_in() {
        for threaded in [false, true] {
            let (host_path, moved, _gone) = missing_reference(if threaded { "scope-job" } else { "scope-sync" });
            let allowed = std::path::Path::new(&host_path).parent().unwrap().join("allowed");
            std::fs::create_dir_all(&allowed).unwrap();
            let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            vectorcraft_engine::file_access::confine(Some(&roots), || io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone()))).unwrap();
            // The preview runs after the confined call has returned.
            set(&app, "xrefPaths", json!({"Plan": moved}));
            let mut run = || {
                pump(&mut app, &ctx);
                if threaded {
                    assert_eq!(jobs.run_all(), 1);
                    pump(&mut app, &ctx);
                }
            };
            if threaded {
                crate::opening::tests::with_threads(run);
            } else {
                run();
            }
            assert_eq!(shown(&app), [("Plan".to_string(), None)], "the reference outside the dialog's roots is not read");
            // OK, pressed outside any roots, reads references in the same scope as the preview.
            host::confirm(&mut app, KIND).unwrap();
            assert!(app.session.active().unwrap().doc.symbols.is_empty(), "OK leaves out what the preview could not read");
        }
    }

    /// A drawing that waited for another one's dialog asks in the file access scope it was opened in.
    #[test]
    fn a_drawing_that_waits_keeps_the_scope_it_was_opened_in() {
        let folder = crate::tests_folder::Folder::new("dxf-waiting-scope");
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&*folder], &[]).unwrap().unwrap();
        let mut app = host::app();
        let confined = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().map(|d| d.scope.is_confined()));
        io::open_bytes(&mut app, "first.dxf", &drawing(), None).unwrap();
        vectorcraft_engine::file_access::confine(Some(&roots), || io::open_bytes(&mut app, "second.dxf", &drawing(), None)).unwrap();
        assert_eq!(confined(&app), Some(false), "the first drawing is still asked about");
        host::cancel(&app, KIND);
        super::super::import_opens::open_next(&mut app);
        assert_eq!(confined(&app), Some(true));
    }

    #[test]
    fn a_request_confined_to_fewer_files_than_the_dialog_cannot_locate_references() {
        for threaded in [false, true] {
            let (host_path, moved, _gone) = missing_reference(if threaded { "editor-scope-job" } else { "editor-scope-sync" });
            let allowed = std::path::Path::new(&host_path).parent().unwrap().join("allowed");
            std::fs::create_dir_all(&allowed).unwrap();
            let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            // A person opens the dialog; a request confined to `allowed` can't locate a reference.
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            for path in [moved.clone(), allowed.join("plan.dxf").to_string_lossy().into_owned()] {
                let r = vectorcraft_engine::file_access::confine(Some(&roots), || host::try_set(&app, KIND, "xrefPaths", json!({"Plan": path})));
                assert!(r.is_err(), "{r:?}");
            }
            assert_eq!(host::fields(&app, KIND)["xrefPaths"], json!({}));
            let mut run = || {
                pump(&mut app, &ctx);
                if threaded {
                    assert_eq!(jobs.run_all(), 1);
                    pump(&mut app, &ctx);
                }
            };
            if threaded {
                crate::opening::tests::with_threads(run);
            } else {
                run();
            }
            assert_eq!(shown(&app), [("Plan".to_string(), None)], "the file outside the request's roots is not read");
            host::confirm(&mut app, KIND).unwrap();
            assert!(app.session.active().unwrap().doc.symbols.is_empty(), "OK does not read it either");
        }
    }

    /// A refused batch keeps the located references, also for a request that may not locate them itself.
    #[test]
    fn a_refused_batch_from_a_narrower_request_keeps_located_references() {
        let (host_path, moved, _gone) = missing_reference("refused-batch");
        let mut app = host::app();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        host::set(&app, KIND, "xrefPaths", json!({"Plan": moved}));
        let located = host::fields(&app, KIND)["xrefPaths"].clone();
        assert!(located.get("Plan").is_some(), "{located}");
        let allowed = std::path::Path::new(&host_path).with_file_name("moved");
        let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
        vectorcraft_engine::file_access::confine(Some(&roots), || {
            crate::dialogs::batch::refused_in::<DxfImportDialog>(&app, &[("xrefPaths", json!({})), ("fit", json!("yes"))]);
        });
        assert_eq!(host::fields(&app, KIND)["xrefPaths"], located);
    }

    #[test]
    fn a_reference_named_past_the_limit_takes_no_path() {
        let (_host_path, moved, gone) = missing_reference("xref-long");
        let long = "P".repeat(vectorcraft_cad::MAX_XREF_NAME + 1);
        let dxf = |pairs: &[(i32, &str)]| pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect::<String>().into_bytes();
        let host = dxf(&[
            (0, "SECTION"),
            (2, "BLOCKS"),
            (0, "BLOCK"),
            (2, &long),
            (70, "4"),
            (10, "0"),
            (20, "0"),
            (1, "plan.dxf"),
            (0, "ENDBLK"),
            (0, "ENDSEC"),
            (0, "SECTION"),
            (2, "ENTITIES"),
            (0, "INSERT"),
            (2, &long),
            (10, "0"),
            (20, "0"),
            (0, "ENDSEC"),
            (0, "EOF"),
        ]);
        let host_path = std::path::Path::new(&moved).with_file_name("long-host.dxf").to_string_lossy().into_owned();
        std::fs::write(&host_path, &host).unwrap();
        let mut app = host::app();
        io::open_bytes(&mut app, &host_path, &host, Some(host_path.clone())).unwrap();
        assert!(host::try_set(&app, KIND, "xrefPaths", json!({long: moved})).is_err(), "the import would never read it");
        assert_eq!(host::fields(&app, KIND)["xrefPaths"], json!({}));
        drop(gone);
    }

    #[test]
    fn a_located_file_shows_as_found_only_once_the_preview_reads_it() {
        let (host_path, moved, _gone) = missing_reference("located-shown");
        let mut app = host::app();
        let ctx = app.ui_ctx.clone().unwrap();
        let bytes = std::fs::read(&host_path).unwrap();
        io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
        let absent = std::path::Path::new(&moved).with_file_name("absent.dxf").to_string_lossy().into_owned();
        set(&app, "xrefPaths", json!({"Plan": absent}));
        assert_eq!(shown(&app), [("Plan".to_string(), None)], "not shown as found before the preview");
        pump(&mut app, &ctx);
        assert_eq!(shown(&app), [("Plan".to_string(), None)], "a located file that is missing stays not found");
        // A file that is there but isn't a drawing the import reads is not found either.
        let junk = std::path::Path::new(&moved).with_file_name("junk.dxf");
        std::fs::write(&junk, "not a drawing").unwrap();
        set(&app, "xrefPaths", json!({"Plan": junk.to_string_lossy()}));
        pump(&mut app, &ctx);
        assert_eq!(shown(&app), [("Plan".to_string(), None)], "a located file that isn't a drawing stays not found");
        set(&app, "xrefPaths", json!({"Plan": moved}));
        pump(&mut app, &ctx);
        assert_eq!(shown(&app), [("Plan".to_string(), Some(moved.clone()))]);
    }

    #[test]
    fn changing_the_choices_while_a_preview_runs_starts_their_preview_at_once() {
        let (host_path, moved, _gone) = missing_reference("stale-preview");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            set(&app, "xrefPaths", json!({"Plan": moved}));
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 1);
            let pending = |app: &VectorcraftApp| {
                app.dialogs().unwrap().with(|h| {
                    let dialog = h.get::<DxfImportDialog>().unwrap();
                    (dialog.pending_preview.as_ref().map(|(key, ..)| *key), dialog.wanted_preview())
                })
            };
            set(&app, "xrefPaths", json!({}));
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 2, "the new choices' preview does not wait for the old one");
            let (key, wanted) = pending(&app);
            assert_eq!(key, wanted);
            // Only one preview of old choices runs besides the current one.
            set(&app, "layout", json!("Missing"));
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 2);
            assert_eq!(jobs.run_all(), 2);
            pump(&mut app, &ctx);
            assert_eq!(jobs.waiting(), 1, "the latest choices' preview starts once the old one ends");
            let (key, wanted) = pending(&app);
            assert_eq!(key, wanted);
        });
    }

    /// Each preview is canceled as soon as its choices change, also while an earlier one still runs and when
    /// the choices go back to those shown.
    #[test]
    fn a_preview_is_canceled_as_soon_as_its_choices_change() {
        let (host_path, moved, _gone) = missing_reference("superseded");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            let token = |app: &VectorcraftApp| {
                app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().pending_preview.as_ref().map(|(.., cancel)| cancel.0.clone()))
            };
            set(&app, "xrefPaths", json!({"Plan": moved}));
            pump(&mut app, &ctx);
            let first = token(&app).unwrap();
            set(&app, "xrefPaths", json!({}));
            pump(&mut app, &ctx);
            let second = token(&app).unwrap();
            assert!(first.is_cancelled() && !second.is_cancelled());
            set(&app, "layout", json!("Missing"));
            pump(&mut app, &ctx);
            assert!(second.is_cancelled(), "the earlier preview still runs");
            assert!(token(&app).is_none(), "two canceled previews still run");
            assert_eq!(jobs.run_all(), 2);
            pump(&mut app, &ctx);
            assert_eq!(jobs.run_all(), 1);
            pump(&mut app, &ctx);
            assert!(app.dialogs().unwrap().with(|h| h.get::<DxfImportDialog>().unwrap().wanted_preview()).is_none(), "the picture is there");
            set(&app, "layout", json!("Model"));
            pump(&mut app, &ctx);
            let away = token(&app).unwrap();
            set(&app, "layout", json!("Missing"));
            pump(&mut app, &ctx);
            assert!(away.is_cancelled() && token(&app).is_none(), "the picture of these choices is there");
        });
    }

    #[test]
    fn choices_the_preview_depends_on_stay_as_filed_while_ok_waits() {
        let (host_path, moved, _gone) = missing_reference("filed");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            let bytes = std::fs::read(&host_path).unwrap();
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            set(&app, "xrefPaths", json!({"Plan": moved}));
            pump(&mut app, &ctx);
            let windows = app.dialogs().unwrap();
            let id = host::open_dialog(&app, KIND).unwrap().id;
            windows.with(|h| h.confirm_by_id(&ctx, id));
            super::super::host::pump(&mut app, &ctx);
            assert_eq!(windows.with(|h| h.held_state(id)), Some(HeldOk::Waiting));
            let before = host::fields(&app, KIND);
            for (field, value) in [("xrefPaths", json!({})), ("layout", json!("Layout1")), ("center", json!(false)), ("scale", json!(2.0))] {
                assert!(host::try_set(&app, KIND, field, value).is_err(), "{field} changes while OK waits");
            }
            assert_eq!(host::fields(&app, KIND), before, "the dialog shows the choices OK imports with");
            assert_eq!(host::fields(&app, KIND)["xrefPaths"], json!({"Plan": moved}));
            assert_eq!(jobs.run_all(), 1);
            finish_preview(&app);
            pump(&mut app, &ctx);
            super::super::host::pump(&mut app, &ctx);
            assert_eq!(windows.with(|h| h.held_state(id)), Some(HeldOk::Accepted));
            assert!(app.session.doc().unwrap().doc.symbols.iter().any(|s| s.name == "Plan"), "the filed reference comes in");
        });
    }

    #[test]
    fn a_reference_gone_before_a_background_place_reads_it_is_reported() {
        let (host_path, moved, _gone) = missing_reference("place-warning");
        crate::opening::tests::with_threads(|| {
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            // The host draws a line of its own besides the reference, so it places without it.
            let host = String::from_utf8(std::fs::read(&host_path).unwrap()).unwrap();
            let line = "  0\nLINE\n 10\n0\n 20\n0\n 11\n5\n 21\n5\n  0\nENDSEC\n  0\nEOF\n";
            let bytes = host.replace("  0\nENDSEC\n  0\nEOF\n", line).into_bytes();
            assert_ne!(bytes, host.as_bytes());
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            crate::place::run(&mut app, &json!({"name": "host.dxf", "dataBase64": vectorcraft_format::base64_encode(&bytes), "template": false}))
                .unwrap();
            set(&app, "xrefPaths", json!({"Plan": moved}));
            pump(&mut app, &ctx);
            assert_eq!(jobs.run_all(), 1);
            assert_eq!(finish_preview(&app).unwrap().symbols.len(), 1);
            pump(&mut app, &ctx);
            host::confirm(&mut app, KIND).unwrap();
            assert_eq!(app.placing.pending.len(), 1);
            std::fs::remove_file(&moved).unwrap();
            app.ui.status.clear();
            assert_eq!(jobs.run_all(), 1);
            crate::placing::poll(&mut app);
            assert!(app.placing.pending.is_empty());
            assert!(app.ui.status.contains("`Plan`") && app.ui.status.contains("wasn't found"), "{}", app.ui.status);
        });
    }

    #[cfg(not(any(target_arch = "wasm32", all(target_os = "freebsd", target_arch = "aarch64"))))]
    #[test]
    fn ok_waits_for_the_matching_preview_jobs_referenced_conversions() {
        vectorcraft_engine::dwg::allow_in_process();
        for replace_preview in [false, true] {
            let (host_path, moved, _gone) = missing_reference(&format!("preview-wait-{replace_preview}"));
            let dwg_path = std::path::Path::new(&moved).with_extension("dwg");
            std::fs::write(&dwg_path, craft_dwg::dxf_to_dwg_as(&drawing(), "AC1018").unwrap()).unwrap();
            crate::opening::tests::with_threads(|| {
                let mut app = host::app();
                let jobs = preview_jobs(&mut app);
                let ctx = app.ui_ctx.clone().unwrap();
                let bytes = std::fs::read(&host_path).unwrap();
                io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
                if replace_preview {
                    set(&app, "xrefPaths", json!({"Plan": moved}));
                    pump(&mut app, &ctx);
                    assert_eq!(jobs.run_all(), 1);
                    assert!(finish_preview(&app).is_some());
                    pump(&mut app, &ctx);
                }
                set(&app, "xrefPaths", json!({"Plan": dwg_path}));
                pump(&mut app, &ctx);
                assert_eq!(jobs.waiting(), 1);
                let windows = app.dialogs().unwrap();
                let id = host::open_dialog(&app, KIND).unwrap().id;
                windows.with(|h| h.confirm_by_id(&ctx, id));
                super::super::host::pump(&mut app, &ctx);
                assert!(app.session.doc().is_err(), "OK does not import while the matching preview is pending");
                assert_eq!(windows.with(|h| h.held_state(id)), Some(HeldOk::Waiting));
                std::thread::spawn(move || assert_eq!(jobs.run_all(), 1)).join().unwrap();
                assert_eq!(finish_preview(&app).unwrap().symbols.len(), 1);
                assert!(app.session.doc().is_err(), "the result must be taken before opening");
                pump(&mut app, &ctx);
                windows.with(|h| {
                    let dialog = h.get::<DxfImportDialog>().unwrap();
                    assert!(dialog.wanted_preview().is_none());
                    assert!(dialog.pending_preview.is_none());
                    assert_eq!(dialog.xref_held.len(), 1, "the dialog holds the matching reference conversion before opening");
                });
                super::super::host::pump(&mut app, &ctx);
                assert_eq!(windows.with(|h| h.held_state(id)), Some(HeldOk::Accepted));
                assert!(app.session.doc().unwrap().doc.symbols.iter().any(|s| s.name == "Plan"));
                windows.with(|h| h.confirm_by_id(&ctx, id));
                assert!(!host::is_open(&app, KIND));
            });
        }
    }

    #[test]
    fn changed_choices_discard_a_pending_preview() {
        for (field, value) in
            [("layout", json!("Missing")), ("xrefPaths", json!({})), ("mergeLayers", json!(true)), ("center", json!(false)), ("scale", json!(2.0))]
        {
            let (host_path, moved, _gone) = missing_reference(field);
            crate::opening::tests::with_threads(|| {
                let mut app = host::app();
                let jobs = preview_jobs(&mut app);
                let ctx = app.ui_ctx.clone().unwrap();
                let bytes = std::fs::read(&host_path).unwrap();
                io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
                set(&app, "xrefPaths", json!({"Plan": moved}));
                pump(&mut app, &ctx);
                jobs.run_all();
                assert!(finish_preview(&app).is_some());
                set(&app, field, value);
                pump(&mut app, &ctx);
                app.dialogs().unwrap().with(|h| {
                    let dialog = h.get::<DxfImportDialog>().unwrap();
                    assert!(dialog.preview.is_none(), "the old result is discarded after changing {field}");
                    assert_eq!(dialog.pending_preview.as_ref().unwrap().0, dialog.wanted_preview().unwrap());
                });
                assert_eq!(jobs.run_all(), 1, "the new choices get their own import");
                finish_preview(&app);
                pump(&mut app, &ctx);
                app.dialogs().unwrap().with(|h| {
                    assert!(h.get::<DxfImportDialog>().unwrap().wanted_preview().is_none(), "the new result is shown");
                });
            });
        }
    }

    #[test]
    fn missing_references_refresh_only_rows_whose_stored_path_changed() {
        let mut app = host::app();
        io::open_bytes(&mut app, "host.dxf", &drawing(), None).unwrap();
        app.dialogs().unwrap().with(|h| {
            let dialog = h.get_mut::<DxfImportDialog>().unwrap();
            let own = XrefRow { name: "Plan".into(), path: "plan.dxf".into(), found: Some("/plan.dxf".into()), looked_for: true };
            let nested = XrefRow { name: "Plan|Doors".into(), path: "old.dxf".into(), found: Some("/old.dxf".into()), looked_for: true };
            dialog.xrefs = vec![own.clone(), nested.clone()];
            let imported = vectorcraft_cad::Imported {
                document: vectorcraft_doc::Document::new(100.0, 100.0),
                warnings: vec![],
                missing_xrefs: vec![
                    vectorcraft_cad::Xref { name: own.name.clone(), path: own.path.clone() },
                    vectorcraft_cad::Xref { name: nested.name.clone(), path: "new.dxf".into() },
                ],
                read_xrefs: vec![],
                checked_xrefs: vec![],
            };
            dialog.add_missing_xrefs(Some(&imported));
            assert_eq!(dialog.xrefs, vec![own, XrefRow { path: "new.dxf".into(), found: None, looked_for: false, ..nested }]);
        });
    }

    #[test]
    fn a_missing_nested_reference_can_be_located_after_preview_and_opened() {
        for (threaded, stored) in [(false, "doors.dxf"), (true, "doors.dxf"), (false, ""), (true, "")] {
            let (host_path, moved, _gone) = missing_reference(if threaded { "nested-job" } else { "nested-sync" });
            let bytes = std::fs::read(&host_path).unwrap();
            let plan = String::from_utf8(bytes.clone()).unwrap().replace("Plan", "Doors").replace("plan.dxf", stored);
            let dir = std::path::Path::new(&host_path).parent().unwrap();
            let plan_path = dir.join("plan.dxf");
            let doors = dir.join("moved/doors.dxf");
            std::fs::write(&plan_path, plan).unwrap();
            std::fs::rename(moved, &doors).unwrap();
            let mut app = host::app();
            let jobs = preview_jobs(&mut app);
            let ctx = app.ui_ctx.clone().unwrap();
            io::open_bytes(&mut app, &host_path, &bytes, Some(host_path.clone())).unwrap();
            let preview = |app: &mut VectorcraftApp| {
                let mut run = || {
                    pump(app, &ctx);
                    if threaded {
                        assert_eq!(jobs.run_all(), 1);
                        pump(app, &ctx);
                    }
                };
                if threaded {
                    crate::opening::tests::with_threads(run);
                } else {
                    run();
                }
            };
            preview(&mut app);
            let xrefs = json!([
                {"name": "Plan", "path": "plan.dxf", "found": plan_path.to_string_lossy(), "checked": true},
                {"name": "Plan|Doors", "path": stored, "found": null, "checked": true},
            ]);
            assert_eq!(host::fields(&app, KIND)["xrefs"], xrefs);
            host::try_set(&app, KIND, "xrefPaths", json!({"Plan|Doors": doors.to_string_lossy()})).unwrap();
            preview(&mut app);
            // The located row shows the file the preview read for it.
            let read = std::path::absolute(&doors).unwrap();
            let xrefs = json!([
                {"name": "Plan", "path": "plan.dxf", "found": plan_path.to_string_lossy(), "checked": true},
                {"name": "Plan|Doors", "path": stored, "found": read.to_string_lossy(), "checked": true},
            ]);
            assert_eq!(host::fields(&app, KIND)["xrefs"], xrefs, "existing rows stay available after locating a reference");
            host::confirm(&mut app, KIND).unwrap();
            assert!(!host::is_open(&app, KIND));
            let doc = &app.session.active().unwrap().doc;
            assert!(doc.symbols.iter().any(|s| s.name == "Plan|Doors"), "the located nested drawing comes in");
        }
    }
}
