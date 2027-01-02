//! The Color Picker (double-click a Fill/Stroke proxy, or `ui.colorPicker`) on the framework's
//! [`ColorPickerDialog`]. With art selected the colour shows on it live as it is picked; OK keeps it
//! as one undo step through `paint.setFill` / `paint.setStroke` and makes the colour the Color
//! Guide's base colour; Cancel puts the art back. Opened for an artboard (Properties › Artboards ›
//! Fill), it shows the colour on the artboard's paper and OK keeps it through
//! `artboard.setProps {index, color}`. For the fill, the stroke and an artboard, preview and OK
//! require the opening document to be active and not reverted since the picker opened.
//!
//! A color row of the 3D and Materials panel, or of an effect's editor in the Appearance panel, opens
//! a picker too ([`open_for_panel`]). It previews nothing; its OK sets the row's color through the
//! panel, under the same document rule.
//!
//! A command dialog's colour row raises a `ColorRequest`; [`pump`] opens a picker over that dialog
//! and answers the row with its OK. Every picker has the Color Swatches view; one over Recolor
//! Artwork shows the library that Limit to Library limits to and the document's swatches as they
//! were before its preview, and its OK on a global or spot swatch gives the row that swatch. The OK for a Save for Web colour table cell shifts the cell's
//! colour in the table instead ([`super::save_for_web::take_palette_pick`]).
//! Over a CMYK document the view maps RGB and Lab swatches to their nearest CMYK reproduction.
//! Inks and grays keep their display colors. A picker for a screen or web color draws all swatches
//! raw. A pick takes the swatch's own color.
//!
//! Fields agents set with `ui.dialog.set`: the framework picker's (`color`, `mode`, `webColors`,
//! `swatches`, `library`). `stroke`, `artboard` and `color` come from the opener.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::{Arc, OnceLock};

use craft::cms::Profile;
use craft::cms::convert::CmykConverter;
use craft::color_ui::ui::{ColorPickerDialog, PickedColor, PickedSwatch, PickerLibrary, PickerSwatches};
use craft::theme::{ModelValues, Srgba};
use craft::ui::dialog::{DialogId, DialogResult, DrawnColors, StackDialog, dialog_id};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::requests::ColorRequest;
use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_color::recolor::ColorKey;
use vectorcraft_color::{Color, GradientKind, GradientStop, Paint};
use vectorcraft_doc::{ColorMode, ColorProfiles, Document, NodeId, NodeKind};
use vectorcraft_engine::cmd::color_value;
use vectorcraft_engine::cmd::swatchlib;
use vectorcraft_engine::script::DialogAnswer;
use vectorcraft_engine::swatch_state::SwatchEdit;

use super::color_context::{OwnerProfiles, OwnerRgb};
use super::preview::LivePreview;
use crate::panels::color::{PRINTED_ROWS, WorkingRgb, gamut, gamut_of, model_values, picked_color};
use crate::panels::swatches::{DOCUMENT_SWATCHES, colour_libraries};
use crate::panels::three_d::{ColorRow, answer_color};
use crate::panels::{color_json, color_key, srgba, swatch_paint_params};
use crate::{VectorcraftApp, screen_color};

/// The characters a proxy shows the paint of ([`vectorcraft_engine::Session::proxy_text_selection`]).
type Characters = Option<(NodeId, usize, usize, bool)>;

type RunSnapshots<T> = BTreeMap<(NodeId, usize), Vec<T>>;
type StopPaint = (Color, f32, Option<String>, f32, Option<[f32; 4]>);
/// How a gradient stop looks, without its midpoint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StopLook {
    offset: f32,
    paint: StopPaint,
    /// The picker's color goes to this stop.
    recolors: bool,
}
const OBJECT_RUN: (NodeId, usize) = (NodeId(0), 0);

/// What a picker's OK writes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Target {
    /// The fill proxy of the document it opened in (`None` with no document open).
    Fill { document: Option<u64>, reverts: u64 },
    /// The stroke proxy of the document it opened in (`None` with no document open).
    Stroke { document: Option<u64>, reverts: u64 },
    /// The active stop of the gradient in the fill or stroke proxy.
    GradientStop {
        document: Option<u64>,
        reverts: u64,
        stroke: bool,
        owner: Option<(NodeId, Option<usize>)>,
        /// The objects selected when the picker opened. The color goes to the stop of each of their gradients.
        objects: BTreeSet<NodeId>,
        /// Type frames selected when the picker opened.
        type_paths: BTreeSet<NodeId>,
        /// The Type tool's selected characters, edited without an owner.
        characters: Characters,
        /// The gradient is the default for new art.
        defaults_only: bool,
        index: usize,
        /// The stops of each gradient when the picker opened, per object and run. Empty for runs without stops.
        stops: RunSnapshots<StopLook>,
        /// Where the runs of the type objects in `stops` started then ([`starts_without_preview`]).
        starts: BTreeMap<NodeId, Vec<usize>>,
    },
    /// The active point of the freeform gradient in the fill or stroke proxy (`characters`: as for a stop).
    FreeformPoint {
        document: Option<u64>,
        reverts: u64,
        stroke: bool,
        owner: Option<(NodeId, Option<usize>)>,
        /// The objects selected when the picker opened. The color goes to the point of each of their freeform gradients.
        objects: BTreeSet<NodeId>,
        /// Type frames selected when the picker opened.
        type_paths: BTreeSet<NodeId>,
        characters: Characters,
        index: usize,
        /// The document positions of each gradient's points when the picker opened, per object and run, used to detect
        /// points shifting indices. Only the new point of each for a point in `added`. Empty for paints without points.
        points: RunSnapshots<Point>,
        added: Option<(u64, Vec<NodeId>)>,
    },
    /// The background color of the artboard with this id, whose number can change while the picker is open.
    Artboard { document: u64, reverts: u64, artboard: u32 },
    /// A colour row `key` of the open dialog `parent`.
    Answer { parent: DialogId, key: String },
    /// A color row of the 3D and Materials or Appearance panel, for the document it opened in.
    Panel { document: u64, reverts: u64, row: ColorRow },
    /// The answer to a running script's `app.showColorPicker`, which opened it on `color`; `cmyk`:
    /// the run's active document is in CMYK; `profiles`: the RGB and CMYK profiles that document is
    /// assigned, which the pick converts through.
    Script { color: Color, cmyk: bool, profiles: (Option<String>, Option<String>) },
    /// An Action Studio paint entry updated in place via `actionStudio.setParams` (no canvas preview).
    ActionStudio { document: u64, reverts: u64, entry: u64 },
    /// An Advanced Search & Replace panel color well (`is_replace = false` for condition row, `true` for Replace).
    SearchReplace { document: u64, reverts: u64, row_id: u64, is_replace: bool },
}

impl Target {
    /// The color the target stores for `c`: an Action Studio entry and a Search & Replace field keep it as picked, and
    /// the art takes it as the active document does ([`in_document_model`]).
    fn takes(&self, app: &VectorcraftApp, c: Color) -> Color {
        match self {
            Self::ActionStudio { .. } | Self::SearchReplace { .. } => c,
            _ => in_document_model(app, c),
        }
    }

    fn in_active_document(&self, app: &VectorcraftApp) -> bool {
        self.document_problem(app).is_none()
    }

    fn document_problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        let (document, reverts) = match self {
            Self::Fill { document, reverts }
            | Self::Stroke { document, reverts }
            | Self::GradientStop { document, reverts, .. }
            | Self::FreeformPoint { document, reverts, .. } => (*document, *reverts),
            Self::Artboard { document, reverts, .. }
            | Self::Panel { document, reverts, .. }
            | Self::ActionStudio { document, reverts, .. }
            | Self::SearchReplace { document, reverts, .. } => (Some(*document), *reverts),
            // A script's picker answers the run whichever document is active.
            Self::Answer { .. } | Self::Script { .. } => return None,
        };
        match (app.session.active(), document) {
            (None, None) => None,
            (Some(st), Some(document)) if st.uid == document && st.reverts == reverts => None,
            (Some(st), Some(document)) if st.uid == document => Some(tl!("The document was reverted. Reopen this dialog to continue.")),
            _ => Some(tl!("The active document changed while the Color Picker was open")),
        }
    }

    /// A gradient picker edits one appearance row by index: when the proxy no longer shows the node
    /// and row it opened on (the selection changed, or a row was removed or reordered so another
    /// row sits at its index), its preview and OK would land on an unrelated gradient. The same goes
    /// for one opened on the default for new art when art comes behind the proxy, or when a text
    /// range supplies a solid color or None while the object and row stay the same, or for one opened on
    /// selected characters when others are selected. A picker for a stop or freeform point writes to each
    /// selected gradient, and one for type frames writes to each selected frame, so the same goes
    /// when the set of selected objects or frames changes. It also goes for a stop or freeform point
    /// when another one took its index ([`stop_replaced`], [`point_replaced`]).
    /// An artboard's picker has nothing to color once its artboard is gone.
    fn paint_row_problem(&self, app: &VectorcraftApp) -> Option<&'static str> {
        let (stroke, owner, type_paths, characters, defaults_only) = match self {
            Self::Artboard { artboard, .. } => return artboard_index(app, *artboard).is_none().then(|| tl!("This artboard was removed.")),
            Self::GradientStop { stroke, owner, type_paths, characters, defaults_only, .. } => {
                (*stroke, *owner, type_paths, *characters, *defaults_only)
            }
            Self::FreeformPoint { stroke, owner, type_paths, characters, .. } => (*stroke, *owner, type_paths, *characters, false),
            _ => return None,
        };
        let selected = proxy_characters(app, stroke);
        let character_color = characters.is_none() && selected.is_some() && {
            let (fill, line) = crate::panels::current_paints(app);
            !matches!(if stroke { line } else { fill }, Paint::Gradient(_))
        };
        let on_characters = characters.is_some();
        let replaced = match self {
            Self::GradientStop { index, stops, starts, .. } => {
                let now = stops_at(app, stroke, owner, !type_paths.is_empty(), on_characters, defaults_only, *index);
                stop_runs_replaced(stops, &now, *starts == starts_without_preview(app, stops, characters))
            }
            Self::FreeformPoint { index, points, added, .. } => {
                let tag = added.as_ref().map(|(tag, _)| *tag);
                // The snapshot of a point added to several gradients at once has only that point of each.
                let index = if tag.is_some() { 0 } else { *index };
                runs_replaced(points, &points_at(app, stroke, owner, on_characters, tag), |before, after| point_replaced(before, after, index))
            }
            _ => false,
        };
        let other_targets = match self {
            Self::GradientStop { objects, .. } => characters.is_none() && !defaults_only && *objects != selected_objects(app),
            Self::FreeformPoint { objects, added, index, .. } => {
                let new_point_gone = added.as_ref().is_some_and(|(tag, ids)| {
                    app.session.added_freeform_point_tag(*index) != Some(*tag)
                        || app.session.active().is_none_or(|doc| doc.selection.subjects() != ids)
                });
                new_point_gone || (characters.is_none() && *objects != selected_objects(app))
            }
            _ => false,
        };
        let moved = if characters.is_some() {
            selected != characters || app.session.tool_paints(stroke)
        } else {
            let current_owner = app.session.proxy_source_id(stroke);
            current_owner != owner || defaults_only != gradient_defaults_only(app, stroke, current_owner)
        };
        (character_color || moved || replaced || other_targets || *type_paths != selected_type_paths(app))
            .then(|| tl!("The gradient changed while the Color Picker was open. Reopen this dialog to continue."))
    }
}

/// One open Color Picker: what the dialog itself does not know.
pub(crate) struct Open {
    /// The dialog's id on the window's host.
    pub id: DialogId,
    /// What its OK writes.
    pub target: Target,
    /// The colour it opened with.
    pub start: Srgba,
    /// What OK does with `start` unchanged.
    pub unchanged: Unchanged,
    /// The removal that detached the original, cleared only by its exact history inverse.
    swatch_deleted: Option<u64>,
    /// The row's opening model values, so clipped display colors do not hide native edits.
    pub start_model: Option<ModelValues>,
    /// The live preview of its colour on the target.
    pub preview: LivePreview,
    /// What its Color Swatches view listed when it opened.
    /// The swatches of its drawing follow later renames ([`Open::follow_listed_swatches`]).
    pub view: ViewSwatches,
    /// The places, among the drawing's swatches in `view`, of those that are gone, each with the removal that only its
    /// exact history inverse takes back; `None` when that is not known.
    detached: HashMap<usize, Option<u64>>,
    /// The Recolor Artwork row it opened for, as its `from` colors and its `to` color; `None`
    /// otherwise. OK answers nothing when the row at its key no longer matches.
    pub row: Option<Value>,
    /// The opening 3D dialog's light list or all six settings of its single light. OK requires the snapshot to still match.
    lights: Option<Value>,
    /// The canvas this picker can sample, when it is the top dialog.
    canvas: Option<CanvasSample>,
    /// The drawing (its uid) whose profiles `profiles` follows; `None` when no drawing owns the color.
    drawing: Option<u64>,
    /// The profiles its RGB fields and gamut warning read colors through.
    profiles: OwnerProfiles,
    /// How it shows that drawing's inks and swatches; `None` with no drawing.
    through: Option<ShownThrough>,
}

impl Open {
    /// Gives the listed swatches of the drawing the names they have after `edit`, and notes the ones that it removes or
    /// brings back: a new swatch can have the name of one that is gone.
    fn follow_listed_swatches(&mut self, edit: &SwatchEdit) {
        let Some((.., swatches)) = self.view.iter_mut().find(|(key, ..)| key == swatchlib::DOCUMENT_SWATCHES) else { return };
        for (at, swatch) in swatches.iter_mut().enumerate() {
            let removal = self.detached.get(&at).copied();
            match edit {
                SwatchEdit::Rename { from, to } if removal.is_none() && swatch.name == *from => swatch.name.clone_from(to),
                SwatchEdit::Presence { name, token, present: false } if removal.is_none() && swatch.name == *name => {
                    self.detached.insert(at, Some(*token));
                }
                SwatchEdit::Presence { name, token, present: true } if removal == Some(Some(*token)) => {
                    swatch.name.clone_from(name);
                    self.detached.remove(&at);
                }
                _ => {}
            }
        }
    }

    /// Takes every listed swatch of the drawing as gone, after more swatch edits than the session keeps notices of.
    fn forget_listed_swatches(&mut self) {
        if let Some((.., swatches)) = self.view.iter().find(|(key, ..)| key == swatchlib::DOCUMENT_SWATCHES) {
            self.detached = (0..swatches.len()).map(|at| (at, None)).collect();
        }
    }
}

/// What a picker shows of its drawing through profiles it took as it was built ([`follow_new_profiles`]).
struct ShownThrough {
    /// The [`vectorcraft_render::color_settings_key`] of those profiles.
    key: u64,
    /// Its CMYK fields convert through the drawing's CMYK profile, not the built-in coated CMYK.
    fields: bool,
    /// Its swatches draw in the colors they print in, as `preview` says.
    printed: bool,
    preview: SwatchPreview,
}

impl ShownThrough {
    fn new(profiles: &cms::Cms, fields: bool, printed: bool, preview: SwatchPreview) -> Self {
        Self { key: vectorcraft_render::color_settings_key(profiles), fields, printed, preview }
    }
}

struct CanvasSample {
    id: egui::Id,
    document: u64,
    reverts: u64,
    request: Option<String>,
}

impl CanvasSample {
    fn opening(app: &VectorcraftApp) -> Option<Self> {
        let id = crate::canvas::canvas_id(crate::doc_windows::current(app)?);
        let st = app.session.active()?;
        Some(Self { id, document: st.uid, reverts: st.reverts, request: None })
    }
}

/// What a picker's OK does when the color is still the one it opened with.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Unchanged {
    /// It writes the color: the opener gave one, or the target has no color of its own.
    Write,
    /// It leaves the artboard, gradient stop or freeform point, which had this color, as it is.
    Keep(Color),
    /// It keeps the fill or stroke at this solid paint, with its swatch link, tint and color model.
    Paint(Paint),
}

impl Unchanged {
    /// The color of the target as the picker opened, when OK keeps it.
    fn color(&self) -> Option<Color> {
        match self {
            Self::Write => None,
            Self::Keep(color) => Some(*color),
            Self::Paint(paint) => paint.color(),
        }
    }
}

impl Open {
    /// Whether OK on `picked` keeps what the target held when the picker opened. CMYK, gray and Lab
    /// values that differ from the target's own are a change, also when they show the same color. So
    /// is the color `swatch` of the swatch it was picked from, unless the target takes that color as its own.
    fn keeps(&self, app: &VectorcraftApp, picked: &PickedColor, swatch: Option<Color>) -> bool {
        self.unchanged.color().is_some_and(|opened| {
            if let Some(swatch) = swatch {
                return swatch == opened || self.target.takes(app, swatch) == opened;
            }
            let typed = picked.model.as_ref().filter(|v| matches!(v.model, "cmyk" | "gray" | "lab"));
            picked.color == self.start && typed.is_none_or(|v| *v == model_values(&opened))
        })
    }

    /// Whether the target still holds what it held when the picker opened.
    fn target_unchanged(&self, app: &VectorcraftApp) -> bool {
        match (&self.unchanged, &self.target) {
            (Unchanged::Write, _) => false,
            (Unchanged::Paint(paint), target) => {
                let stroke = matches!(target, Target::Stroke { .. });
                let (fill, line) = app.session.proxy_paints();
                let shown = if stroke { line } else { fill };
                ((self.swatch_deleted.is_none() && shown == *paint) || shown == current_paint(app, paint, self.swatch_deleted.is_some()))
                    && app.session.proxy_shows_all(stroke)
            }
            (Unchanged::Keep(color), Target::Artboard { artboard, .. }) => app
                .session
                .active()
                .and_then(|st| st.doc.artboards.iter().find(|board| board.id == *artboard))
                .is_some_and(|artboard| artboard.color.unwrap_or(Color::WHITE) == *color),
            (Unchanged::Keep(color), target) => {
                let stroke = match target {
                    Target::GradientStop { stroke, .. } | Target::FreeformPoint { stroke, .. } => *stroke,
                    _ => matches!(target, Target::Stroke { .. }),
                };
                let (now, _, unchanged) = proxy_target(app, stroke, None);
                if unchanged != Unchanged::Keep(*color) {
                    return false;
                }
                match (target, &now) {
                    (
                        Target::GradientStop { document, reverts, stroke, owner, type_paths, characters, defaults_only, index, stops, .. },
                        Target::GradientStop {
                            document: doc,
                            reverts: rev,
                            stroke: line,
                            owner: row,
                            type_paths: paths,
                            characters: text,
                            defaults_only: defaults,
                            index: current,
                            stops: current_stops,
                            ..
                        },
                    ) => {
                        (document, reverts, stroke, owner, type_paths, characters, defaults_only, index)
                            == (doc, rev, line, row, paths, text, defaults, current)
                            && !runs_replaced(stops, current_stops, |before, after| {
                                let color = |stops: &[StopLook]| stops.iter().find(|stop| stop.recolors).map(|stop| stop.paint.0);
                                stop_replaced(before, after) || color(before) != color(after)
                            })
                    }
                    (
                        Target::FreeformPoint { document, reverts, stroke, owner, type_paths, characters, index, .. },
                        Target::FreeformPoint {
                            document: doc,
                            reverts: rev,
                            stroke: line,
                            owner: row,
                            type_paths: paths,
                            characters: text,
                            index: current,
                            ..
                        },
                    ) => (document, reverts, stroke, owner, type_paths, characters, index) == (doc, rev, line, row, paths, text, current),
                    _ => now == *target,
                }
            }
        }
    }
}

/// Forward committed swatch changes before either dialog consumes a picker answer. Only the
/// link changes: the captured color still decides whether the user changed the opening color. The
/// swatches a picker lists and the Swatches panel's selection follow the renames and deletions too.
pub(crate) fn follow_swatch_renames(app: &mut VectorcraftApp) {
    let (changes, lost) = app.session.take_swatch_notifications();
    if lost {
        for open in &mut app.color_dialogs.pickers {
            open.forget_listed_swatches();
            if let Unchanged::Paint(paint) = &mut open.unchanged
                && let Some(color) = paint.color()
            {
                *paint = Paint::solid(color);
                open.swatch_deleted = None;
            }
        }
        super::gradient_stop::forget_swatch_pick(app);
        crate::panels::swatches::forget_selected_swatches(app);
        crate::panels::search_replace::forget_swatch_picks(app);
    }
    for change in changes {
        let uid = change.document;
        crate::panels::swatches::follow_swatch_edit(app, uid, &change.edit);
        crate::panels::search_replace::follow_swatch_edit(app, uid, &change.edit);
        for open in &mut app.color_dialogs.pickers {
            if open.drawing == Some(uid) {
                open.follow_listed_swatches(&change.edit);
            }
            if matches!(&open.target, Target::Fill { document: Some(document), .. } | Target::Stroke { document: Some(document), .. } if *document == uid)
                && let Unchanged::Paint(Paint::Solid { swatch: Some(name), .. }) = &mut open.unchanged
            {
                match &change.edit {
                    SwatchEdit::Rename { from, to } if open.swatch_deleted.is_none() && name == from => name.clone_from(to),
                    SwatchEdit::Presence { name: removed, token, present: false } if open.swatch_deleted.is_none() && name == removed => {
                        open.swatch_deleted = Some(*token);
                    }
                    SwatchEdit::Presence { name: restored, token, present: true } if open.swatch_deleted == Some(*token) => {
                        name.clone_from(restored);
                        open.swatch_deleted = None;
                    }
                    _ => {}
                }
            }
        }
        // The gradient popover intentionally falls back after a history restore.
        if !change.history
            && let SwatchEdit::Rename { from, to } = change.edit
        {
            super::gradient_stop::follow_swatch_rename(app, uid, &from, &to);
        }
    }
}

/// The records of the colour area's open dialogs: one holder, so the app has one field for them.
#[derive(Default)]
pub(crate) struct ColorDialogs {
    // PLAN: the `Open` records of color_balance, saturate and recolor come from color-w18 and color-w19.
    pub balance: Option<super::color_balance::Open>,
    pub saturate: Option<super::saturate::Open>,
    pub recolor: Option<super::recolor::Open>,
    pub pickers: Vec<Open>,
    /// The open dialogs that belong to a drawing: those bound as they opened ([`ColorDialogs::bind`]), and the others from
    /// the first pass that finds their drawing ([`draw_rows_in_print`]).
    bound: Vec<Bound>,
    /// The opening, owner, owner activity, deciding color mode and assigned profiles, and active and working color
    /// settings of each dialog's last mapping.
    drawn_rows: Vec<DrawnRowsKey>,
}

/// An open dialog of the drawing `owner` (its uid), whose colors it reads through `profiles`.
struct Bound {
    id: DialogId,
    owner: u64,
    profiles: OwnerProfiles,
    /// The serial of the dialog's opening, from the first pass that finds it open.
    opening: Option<u64>,
}

impl ColorDialogs {
    /// Binds the open dialog `id` to the drawing `owner`: its rows show colors through `profiles`, which follows that
    /// drawing until the dialog closes, and its color requests open pickers for that drawing. A dialog that reuses an
    /// id takes the earlier one's place.
    pub(super) fn bind(&mut self, id: DialogId, owner: u64, profiles: OwnerProfiles) {
        self.bound.retain(|bound| bound.id != id);
        self.bound.push(Bound { id, owner, profiles, opening: None });
    }

    /// The drawing (its uid) that dialog `id` is bound to.
    pub(super) fn bound_to(&self, id: DialogId) -> Option<u64> {
        self.bound.iter().find(|bound| bound.id == id).map(|bound| bound.owner)
    }
}

/// Identifies a dialog's drawing, its assigned profiles, and the color settings used to build its mapping.
#[derive(PartialEq, Eq)]
struct DrawnRowsKey {
    serial: u64,
    owner: Option<u64>,
    owner_is_active: bool,
    cmyk: bool,
    export_cmyk: Option<bool>,
    assigned_profiles: Option<ColorProfiles>,
    color_key: u64,
    working_color_key: u64,
}

/// The proxy shows the default for new art when the active tool paints with its color.
/// Otherwise, a proxy without an owner shows the default unless it shows a symbol instance's object.
fn gradient_defaults_only(app: &VectorcraftApp, stroke: bool, owner: Option<(NodeId, Option<usize>)>) -> bool {
    if app.session.tool_paints(stroke) {
        return true;
    }
    owner.is_none() && !app.session.active().is_some_and(|st| st.selection.symbol_part.is_some())
}

fn selected_objects(app: &VectorcraftApp) -> BTreeSet<NodeId> {
    app.session.active().map(|st| st.selection.objects.iter().copied().collect()).unwrap_or_default()
}

fn selected_type_paths(app: &VectorcraftApp) -> BTreeSet<NodeId> {
    if app.session.active().is_some_and(|st| st.selection.is_type_paths()) { selected_objects(app) } else { BTreeSet::new() }
}

fn proxy_characters(app: &VectorcraftApp, stroke: bool) -> Characters {
    app.session.proxy_text_selection().filter(|_| !app.session.proxy_character_paints(stroke).is_empty())
}

/// What the fill or stroke proxy opens on, its starting color, and what OK does with that color
/// unchanged: when the proxy holds a gradient, the active stop (or freeform point) so picking a
/// color edits that stop instead of replacing the gradient with a solid color. `paint` stands for
/// the proxy's paint (the fill of the selected characters). A freeform gradient on no object
/// (the default for new art) has stops to edit and no points.
fn proxy_target(app: &VectorcraftApp, stroke: bool, paint: Option<Paint>) -> (Target, Color, Unchanged) {
    let (document, reverts) = app.session.active().map_or((None, 0), |st| (Some(st.uid), st.reverts));
    let paint = paint.unwrap_or_else(|| {
        let (f, s) = crate::panels::current_paints(app);
        if stroke { s } else { f }
    });
    let fallback = if stroke { Target::Stroke { document, reverts } } else { Target::Fill { document, reverts } };
    // The selected stop or point is one of the active proxy's gradient.
    let in_front = stroke != app.session.fill_active;
    let owner = app.session.proxy_source_id(stroke);
    let type_paths = selected_type_paths(app);
    let defaults_only = gradient_defaults_only(app, stroke, owner);
    // Selected characters are edited through the selection, not through the type object that holds them.
    let characters = if defaults_only { None } else { proxy_characters(app, stroke) };
    let owner = owner.filter(|_| characters.is_none());
    match paint {
        Paint::Solid { color, .. } => (fallback, color, Unchanged::Paint(paint)),
        Paint::Gradient(g) if !defaults_only && crate::panels::gradient::proxy_edits_points(app, &g, stroke) => {
            let f = match app.session.proxy_freeform(stroke) {
                Some((f, _)) => std::borrow::Cow::Owned(f),
                None => crate::panels::gradient::shown_points(&g),
            };
            if !f.points.is_empty() {
                let index = app.session.selected_freeform_point().filter(|i| in_front && *i < f.points.len()).unwrap_or(0);
                let color = f.points[index].color;
                let objects = selected_objects(app);
                let added = app
                    .session
                    .added_freeform_point_tag(index)
                    .filter(|_| in_front)
                    .zip(app.session.active().map(|doc| doc.selection.subjects().to_vec()));
                let points = points_at(app, stroke, owner, characters.is_some(), added.as_ref().map(|(tag, _)| *tag));
                return (
                    Target::FreeformPoint { document, reverts, stroke, owner, objects, type_paths, characters, index, points, added },
                    color,
                    Unchanged::Keep(color),
                );
            }
            let color = app.session.last_solid;
            (fallback, color, Unchanged::Keep(color))
        }
        Paint::Gradient(g) if !g.gradient.stops.is_empty() => {
            let index = app.session.selected_stop().filter(|_| in_front).unwrap_or(0).min(g.gradient.stops.len() - 1);
            let color = g.gradient.stops[index].color;
            let stops = stops_at(app, stroke, owner, !type_paths.is_empty(), characters.is_some(), defaults_only, index);
            let objects = selected_objects(app);
            let starts = starts_without_preview(app, &stops, characters);
            (
                Target::GradientStop { document, reverts, stroke, owner, objects, type_paths, characters, defaults_only, index, stops, starts },
                color,
                Unchanged::Keep(color),
            )
        }
        Paint::Gradient(_) => {
            let color = app.session.last_solid;
            (fallback, color, Unchanged::Keep(color))
        }
        Paint::None | Paint::Pattern { .. } => (fallback, app.session.last_solid, Unchanged::Write),
    }
}

/// The owner a screen pick for picker `id` is taken by.
pub(crate) fn owner(id: DialogId) -> impl Hash {
    ("color-picker", id)
}

/// The Color Picker that is open, newest last, that a screen pick can go to.
pub(crate) fn open_picker(app: &VectorcraftApp) -> Option<DialogId> {
    let dialogs = app.dialogs()?;
    let open = |id: DialogId| dialogs.with(|h| h.get_by_id::<ColorPickerDialog>(id).is_some());
    app.color_dialogs.pickers.iter().rev().map(|o| o.id).find(|&id| open(id))
}

/// `dialog`, a picker for a screen color, with the document's swatches and the swatch libraries in its Color Swatches
/// view: solid colours only, tints as their colour.
pub(crate) fn with_screen_swatches(app: &VectorcraftApp, dialog: ColorPickerDialog) -> ColorPickerDialog {
    with_swatch_view(app, dialog, false, None, SwatchPreview::Picker)
}

/// `dialog` with the Color Swatches view `cells` of `listed`. The fields show a picked CMYK or Lab swatch in its own
/// values, and an edit of one value keeps the others.
fn with_swatches(dialog: ColorPickerDialog, cells: PickerSwatches, listed: &ViewSwatches) -> ColorPickerDialog {
    let own_values = |swatch: &vectorcraft_color::Swatch| {
        let color = swatch.paint.color()?;
        matches!(color, Color::Cmyk { .. } | Color::Lab { .. }).then(|| model_values(&color))
    };
    let values: Vec<Vec<Option<ModelValues>>> = listed.iter().map(|(.., swatches)| swatches.iter().map(own_values).collect()).collect();
    dialog.swatch_view(cells).swatch_values(move |at| values.get(at.library)?.get(at.index).copied().flatten())
}

/// Lists the swatches of `doc`, unless `include_document` is false (its drawing has closed), and every library. The
/// colors show through `profiles`, or the active ones without them. Also returns the listed swatches so a pick can be
/// resolved by its position in the view.
fn swatch_view_of(
    app: &VectorcraftApp,
    doc: Option<&Document>,
    profiles: Option<&cms::Cms>,
    include_document: bool,
) -> (PickerSwatches, ViewSwatches) {
    let listed = view_libraries(app, doc, include_document);
    (swatch_cells(&listed, profiles), listed)
}

/// The cells of a Color Swatches view that lists `listed`, in the colors that `profiles`, or the active ones without
/// them, show the swatches in.
fn swatch_cells(listed: &ViewSwatches, profiles: Option<&cms::Cms>) -> PickerSwatches {
    let libraries = listed
        .iter()
        .map(|(_, name, swatches)| {
            let cells = swatches
                .iter()
                .filter_map(|s| {
                    let color = s.paint.color()?;
                    let shown = profiles.map_or_else(
                        || srgba(&color),
                        |profiles| {
                            let rgb = profiles.display_rgb(&color).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                            let [r, g, b] = rgb.map(|v| f32::from(v) / 255.0);
                            Srgba::rgb(r, g, b)
                        },
                    );
                    Some((Label::from(s.name.clone()), shown))
                })
                .collect();
            PickerLibrary::new(name.clone(), cells)
        })
        .collect();
    PickerSwatches::new(libraries, tl!("Open a document to see its swatches."))
}

/// How a picker's Color Swatches view draws its swatches over a CMYK document ([`drawn_in_print`]).
#[derive(Clone)]
pub(super) enum SwatchPreview {
    /// A picker whose OK takes the RGB color a swatch shows.
    Picker,
    /// A picker whose OK takes a swatch in its own values.
    Native,
    /// Recolor takes Lab and untinted global or spot swatches in their own values. Other swatches use the RGB color shown.
    Recolor,
    /// Previews the displayed color as CMYK export writes it, converting 8-bit sRGB to 8-bit CMYK with the export profile and intent.
    Raster,
    /// A dimension's paint: `None` for Dimension Tool Options, whose rows and picker follow the active document.
    Dimension(Option<super::dimension::PickedInk>),
}

impl SwatchPreview {
    /// Whether `swatch`, of the color `color`, draws as its own values print rather than as the RGB color it shows prints.
    fn prints_native(&self, swatch: &vectorcraft_color::Swatch, color: &Color) -> bool {
        match self {
            Self::Native => true,
            Self::Recolor => matches!(color, Color::Lab { .. }) || recolor_keeps_swatch(swatch),
            Self::Picker | Self::Raster | Self::Dimension(_) => false,
        }
    }
}

/// `dialog` with the swatches of the active document and the swatch libraries in its Color Swatches view, drawn as
/// [`drawn_in_print`] says. Its CMYK fields convert through the CMYK profile that the swatches show in
/// ([`with_fields_in`]).
pub(super) fn with_swatch_view(
    app: &VectorcraftApp,
    dialog: ColorPickerDialog,
    cmyk: bool,
    inks: Option<&Arc<cms::Cms>>,
    preview: SwatchPreview,
) -> ColorPickerDialog {
    let doc = app.session.active().map(|st| st.doc.as_ref());
    let (swatches, listed) = swatch_view_of(app, doc, None, true);
    let profiles = inks.cloned().or_else(|| doc.map(vectorcraft_engine::cmd::colormgmt::doc_cms)).unwrap_or_else(cms::active);
    let dialog = drawn_in_print(with_fields_in(dialog, &profiles), &swatches, &listed, cmyk, Some(&profiles), preview);
    with_swatches(dialog, swatches, &listed)
}

/// `dialog`, a picker whose OK takes the RGB color it shows, with its CMYK fields converting through the CMYK profile of
/// `profiles`, those that its swatches show in. Editing an ink of a picked swatch gives the color that the inks have
/// there. A profile without a converter leaves the built-in coated CMYK ([`working_cmyk`]).
fn with_fields_in(dialog: ColorPickerDialog, profiles: &cms::Cms) -> ColorPickerDialog {
    match working_cmyk(profiles) {
        Some(converter) => dialog.cmyk(&converter),
        None => dialog,
    }
}

/// Maps RGB and Lab swatches to their nearest CMYK reproduction for print in a CMYK document, each
/// from its color in `cells`, which lists the swatches of `view` one for one. Inks and grays keep
/// their display colors. For screen or web colors, `cmyk` is false and all swatches draw raw. `inks`
/// supplies the owning document's profiles, or the active document's without an owner. The mapping changes only
/// how the swatches draw: the dialog holds a picked swatch's color in `cells`. A swatch that `preview` takes in its
/// own values is mapped from them.
fn drawn_in_print(
    dialog: ColorPickerDialog,
    cells: &PickerSwatches,
    view: &ViewSwatches,
    cmyk: bool,
    inks: Option<&Arc<cms::Cms>>,
    preview: SwatchPreview,
) -> ColorPickerDialog {
    if !cmyk {
        return dialog;
    }
    // The swatches with their colors in `cells`. `None`: an ink or a gray, which prints as it is.
    let colors: Vec<Vec<_>> = cells
        .libraries
        .iter()
        .zip(view)
        .map(|(library, (_, _, swatches))| {
            library
                .swatches
                .iter()
                .zip(swatches)
                .map(|((_, shown), swatch)| {
                    let color = swatch.paint.color()?;
                    (matches!(preview, SwatchPreview::Raster | SwatchPreview::Dimension(_)) || matches!(color, Color::Rgb { .. } | Color::Lab { .. }))
                        .then(|| (color, *shown, preview.prints_native(swatch, &color), OnceLock::<Srgba>::new()))
                })
                .collect()
        })
        .collect();
    let profiles = inks.cloned().unwrap_or_else(cms::active);
    let gamut = gamut_of(profiles.clone());
    dialog.swatches_drawn(move |at| {
        let (color, shown, native, mapped) = colors.get(at.library)?.get(at.index)?.as_ref()?;
        Some(match &preview {
            SwatchPreview::Dimension(Some(ink)) => ink.printed(*shown),
            SwatchPreview::Dimension(None) => super::dimension::printed_picker_color(*shown, None),
            SwatchPreview::Native | SwatchPreview::Recolor if *native => {
                *mapped.get_or_init(|| crate::panels::color::printable_native_display(&profiles, color, *shown))
            }
            SwatchPreview::Raster => *mapped.get_or_init(|| raster_background_preview(&profiles, *shown)),
            SwatchPreview::Picker | SwatchPreview::Native | SwatchPreview::Recolor => *mapped.get_or_init(|| {
                #[cfg(test)]
                vectorcraft_ui_dialogs::panels::color::GAMUT_MAPS.set(vectorcraft_ui_dialogs::panels::color::GAMUT_MAPS.get() + 1);
                gamut.nearest(*shown).unwrap_or(*shown)
            }),
        })
    })
}

/// The libraries a picker's Color Swatches view lists, as it opened: each with its Limit to Library
/// key, its name and its colour swatches, one for one with the view's cells.
pub(crate) type ViewSwatches = Vec<(String, Label, Vec<vectorcraft_color::Swatch>)>;

/// The libraries of [`swatch_view_of`] in its order.
fn view_libraries(app: &VectorcraftApp, doc: Option<&Document>, include_document: bool) -> ViewSwatches {
    let solid = |swatches: &mut dyn Iterator<Item = &vectorcraft_color::Swatch>| -> Vec<vectorcraft_color::Swatch> {
        swatches.filter(|s| s.paint.color().is_some()).cloned().collect()
    };
    let mut libraries = Vec::new();
    if include_document {
        libraries.push((
            swatchlib::DOCUMENT_SWATCHES.to_string(),
            Label::from(DOCUMENT_SWATCHES),
            doc.map(|doc| solid(&mut doc.swatches.iter().chain(doc.swatch_groups.iter().flat_map(|g| g.swatches.iter())))).unwrap_or_default(),
        ));
    }
    for lib in colour_libraries(app) {
        let swatches = swatchlib::library(&app.session, &lib.id)
            .map(|(_, l)| solid(&mut l.swatches.iter().chain(l.groups.iter().flat_map(|g| g.swatches.iter()))))
            .unwrap_or_default();
        libraries.push((lib.id.clone(), Label::from(lib.name.clone()), swatches));
    }
    libraries
}

fn recolor_keeps_swatch(swatch: &vectorcraft_color::Swatch) -> bool {
    (swatch.global || swatch.spot) && matches!(swatch.paint, Paint::Solid { swatch: None, .. })
}

/// The swatch a Color Picker over Recolor Artwork answered with: `Some((swatch, color))` for a
/// global or spot swatch that is not a tint of another one (`{name, library}` and its colour, in its
/// own model), `None` for another swatch; outer `None` when the view has no such swatch. `view` is
/// what the picker's view listed when it opened.
fn picked_row_swatch(app: &mut VectorcraftApp, view: &ViewSwatches, picked: PickedSwatch) -> Option<Option<(Value, Color)>> {
    let (key, _, swatches) = view.get(picked.library)?;
    let s = swatches.get(picked.index)?;
    let keeps = recolor_keeps_swatch(s);
    let color = s.paint.color()?;
    if keeps
        && swatches[..picked.index].iter().any(|w| {
            w.name == s.name
                && matches!(w.paint, Paint::Solid { swatch: None, .. })
                && w.paint.color().is_some_and(|c| ColorKey::of(&c) == ColorKey::of(&color))
        })
    {
        app.status("The swatch could not be kept because another swatch has its name and color.");
        return Some(None);
    }
    Some(keeps.then(|| (json!({"name": s.name, "library": key}), color)))
}

/// The color of the swatch at `picked` in `view`, in its own model. `None` when `view` has no such swatch.
fn swatch_color(view: &ViewSwatches, picked: PickedSwatch) -> Option<Color> {
    view.get(picked.library)?.2.get(picked.index)?.paint.color()
}

/// The swatch at `picked` in the view of the picker `open`, as the view listed it: linked to the swatch of the active
/// document, or, for a swatch of a library and one that is gone, its color in its own model. `None` when the view has no
/// such swatch.
fn swatch_pick(app: &VectorcraftApp, open: &Open, picked: PickedSwatch) -> Option<crate::color_fields::ColorPick> {
    use crate::color_fields::ColorPick;

    let (key, _, swatches) = open.view.get(picked.library)?;
    let swatch = swatches.get(picked.index)?;
    let linked = key == swatchlib::DOCUMENT_SWATCHES && !open.detached.contains_key(&picked.index);
    let of_document = app.session.active().filter(|_| linked);
    of_document.and_then(|st| ColorPick::swatch(st.uid, &st.doc, &swatch.name, None)).or_else(|| swatch.paint.color().map(ColorPick::color))
}

/// Where the first swatch `name` of library `key` with colour `c` (compared as colour keys, as
/// `recolor.apply` finds it) stands in `view`, for a picker reopened over a Recolor Artwork row
/// that has it.
fn view_place(app: &VectorcraftApp, view: &ViewSwatches, name: &str, key: &str, c: &Color) -> Option<PickedSwatch> {
    let key = if key == swatchlib::DOCUMENT_SWATCHES { key.to_string() } else { swatchlib::library(&app.session, key)?.0.id };
    view.iter().enumerate().find_map(|(li, (k, _, swatches))| {
        if k != &key {
            return None;
        }
        let fits = |s: &vectorcraft_color::Swatch| {
            s.name == name
                && matches!(s.paint, Paint::Solid { swatch: None, .. })
                && s.paint.color().is_some_and(|w| ColorKey::of(&w) == ColorKey::of(c))
        };
        swatches.iter().position(fits).map(|i| PickedSwatch::new(li, i))
    })
}

/// The CMYK profile of `inks` as the picker's CMYK converter, so its CMYK fields follow the document's
/// inks; `None` (the picker's built-in coated CMYK) when the profile can't link to sRGB.
fn working_cmyk(inks: &cms::Cms) -> Option<CmykConverter> {
    let bytes = cms::icc_bytes(&inks.settings().cmyk).ok()?;
    CmykConverter::new(Arc::new(Profile::parse(&bytes).ok()?)).ok()
}

/// The color a script's picker gives for `picked` in the script's document assigned `profiles`
/// (`cmyk`: a CMYK document), which separates through that document's CMYK profile. A pick in
/// display sRGB (a hex value, a sample, HSB) is that sRGB color in the document's RGB space; RGB
/// values typed into the picker are in the active RGB space, and convert from it to the document's
/// RGB space when the two differ. CMYK, gray and Lab values stay as they are.
fn script_pick(picked: &PickedColor, cmyk: bool, profiles: &(Option<String>, Option<String>)) -> Color {
    let shown = cms::active();
    let own = cms::for_document(profiles.0.as_deref(), profiles.1.as_deref());
    let c = match picked.model.as_ref().map(|v| v.model) {
        None | Some("hsb") => screen_color::sampled(&own, [picked.color.r, picked.color.g, picked.color.b]),
        Some(_) => {
            let c = picked_color(picked);
            if matches!(c, Color::Rgb { .. }) && shown.settings().rgb != own.settings().rgb {
                shown.convert_into(&own, &c, own.settings().intent)
            } else {
                c
            }
        }
    };
    cms::with_active(own, || in_model(cmyk, c))
}

/// `ui.colorPicker {stroke?, artboard?, color?}`: open the picker for the fill (or stroke) proxy,
/// or for artboard `artboard`'s background color, starting from `color`, else the proxy's color
/// or the artboard's color (white when it has none). An error with no document open.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    open_on(app, p, None)
}

/// [`open`], with `paint` in place of the fill (or stroke) proxy's paint: the selected characters'.
pub(super) fn open_on(app: &mut VectorcraftApp, p: &Value, paint: Option<Paint>) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document open".into());
    }
    // Queued session edits predate this picker and belong only to dialogs already open.
    follow_swatch_renames(app);
    let stroke = p.get("stroke").and_then(Value::as_bool).unwrap_or(!app.session.fill_active);
    let artboard = match p.get("artboard") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let index = v.as_u64().and_then(|i| usize::try_from(i).ok());
            let found = index.and_then(|i| {
                let st = app.session.active()?;
                let board = st.doc.artboards.get(i)?;
                Some((st.uid, st.reverts, board.id, board.color.unwrap_or(Color::WHITE)))
            });
            Some(found.ok_or("no such artboard")?)
        }
    };
    let (target, default_color, unchanged) = match artboard {
        Some((document, reverts, artboard, c)) => (Target::Artboard { document, reverts, artboard }, c, Unchanged::Keep(c)),
        None => proxy_target(app, stroke, paint),
    };
    let color = match p.get("color") {
        Some(v) => color_value(v).ok_or_else(|| format!("bad color {v}"))?,
        None => default_color,
    };
    let dialogs = app.dialogs().ok_or("no window")?;
    let key = match (artboard, stroke) {
        (Some(_), _) => "artboard",
        (None, true) => "stroke",
        (None, false) => "fill",
    };
    let cmyk = app.session.active().is_some_and(|s| s.doc.color_mode == ColorMode::Cmyk);
    // The picker stays open while another drawing is in front: its fields keep reading this drawing's colors.
    let profiles = OwnerProfiles::of_active(app);
    let drawing = app.session.active().map(|st| st.uid);
    let own_fields = cmyk || matches!(color, Color::Cmyk { .. });
    let (dialog, view, through) =
        with_followed_swatches(app, picker(app, key, &color, cmyk, None), &profiles, cmyk, own_fields, SwatchPreview::Native);
    let mut dialog = dialog.gamut(profiles.gamut()).working_rgb(OwnerRgb(profiles.clone()));
    let start = opened_on(&dialog, &color);
    // The host replaces a picker only for the same document and artboard.
    if let Some((document, _, artboard, _)) = artboard {
        dialog = dialog.instance((document, artboard));
    }
    let canvas = CanvasSample::opening(app);
    if let Some(canvas) = &canvas {
        dialog = dialog.canvas(canvas.id);
    }
    let id = dialogs.with(|h| h.open(dialog));
    // A picker the open replaced leaves its preview behind: end it.
    if let Some(at) = app.color_dialogs.pickers.iter().position(|open| open.id == id) {
        let retired = app.color_dialogs.pickers.remove(at);
        if retired.target.in_active_document(app) {
            let _ = app.session.cancel_interaction();
        }
    }
    // A color the opener gave is written also when it is left as it is.
    let unchanged = if p.get("color").is_some() { Unchanged::Write } else { unchanged };
    app.color_dialogs.pickers.push(Open {
        id,
        target,
        start,
        unchanged,
        swatch_deleted: None,
        detached: HashMap::new(),
        start_model: None,
        preview: LivePreview::default(),
        view,
        row: None,
        lights: None,
        canvas,
        drawing,
        profiles,
        through,
    });
    Ok(Value::Null)
}

/// Opens the Color Picker to set a color well in the Advanced Search & Replace panel. It opens on `color`, or on black for
/// a well that has none, where OK writes the color also when it is still black.
pub(crate) fn open_for_search_replace(app: &mut VectorcraftApp, row_id: u64, is_replace: bool, color: Option<Color>) -> Result<Value, String> {
    let (document, reverts) = app.session.active().map(|st| (st.uid, st.reverts)).ok_or("no document open")?;
    // Queued session edits predate this picker and belong only to dialogs already open.
    follow_swatch_renames(app);
    let target = Target::SearchReplace { document, reverts, row_id, is_replace };
    let unchanged = color.map_or(Unchanged::Write, Unchanged::Keep);
    let color = color.unwrap_or(Color::BLACK);
    let cmyk = app.session.active().is_some_and(|s| s.doc.color_mode == ColorMode::Cmyk);
    let dialogs = app.dialogs().ok_or("no window")?;
    let profiles = OwnerProfiles::of_active(app);
    let drawing = app.session.active().map(|st| st.uid);
    let own_fields = cmyk || matches!(color, Color::Cmyk { .. });
    let (dialog, view, through) =
        with_followed_swatches(app, picker(app, "advancedSearchReplace", &color, cmyk, None), &profiles, cmyk, own_fields, SwatchPreview::Native);
    let mut dialog = dialog.gamut(profiles.gamut()).working_rgb(OwnerRgb(profiles.clone()));
    let start = opened_on(&dialog, &color);
    dialog = dialog.instance((document, row_id, is_replace));
    let canvas = CanvasSample::opening(app);
    if let Some(canvas) = &canvas {
        dialog = dialog.canvas(canvas.id);
    }
    let id = dialogs.with(|h| h.open(dialog));
    if let Some(at) = app.color_dialogs.pickers.iter().position(|open| open.id == id) {
        let retired = app.color_dialogs.pickers.remove(at);
        if retired.target.in_active_document(app) {
            let _ = app.session.cancel_interaction();
        }
    }
    app.color_dialogs.pickers.push(Open {
        id,
        target,
        start,
        unchanged,
        swatch_deleted: None,
        detached: HashMap::new(),
        start_model: None,
        preview: LivePreview::default(),
        view,
        row: None,
        lights: None,
        canvas,
        drawing,
        profiles,
        through,
    });
    Ok(Value::Null)
}

/// Opens the Color Picker (matching the Swatches and Fill/Stroke pickers) to update an Action
/// Studio paint entry's recorded color in place.
pub(crate) fn open_for_action_studio(app: &mut VectorcraftApp, entry: u64, color: Color) -> Result<Value, String> {
    let (document, reverts) = app.session.active().map(|st| (st.uid, st.reverts)).ok_or("no document open")?;
    let target = Target::ActionStudio { document, reverts, entry };
    let unchanged = Unchanged::Keep(color);
    let cmyk = app.session.active().is_some_and(|s| s.doc.color_mode == ColorMode::Cmyk);
    let dialogs = app.dialogs().ok_or("no window")?;
    let profiles = OwnerProfiles::of_active(app);
    let drawing = app.session.active().map(|st| st.uid);
    let own_fields = cmyk || matches!(color, Color::Cmyk { .. });
    let (dialog, view, through) =
        with_followed_swatches(app, picker(app, "actionStudio", &color, cmyk, None), &profiles, cmyk, own_fields, SwatchPreview::Native);
    let mut dialog = dialog.gamut(profiles.gamut()).working_rgb(OwnerRgb(profiles.clone()));
    let start = opened_on(&dialog, &color);
    dialog = dialog.instance((document, entry));
    let canvas = CanvasSample::opening(app);
    if let Some(canvas) = &canvas {
        dialog = dialog.canvas(canvas.id);
    }
    let id = dialogs.with(|h| h.open(dialog));
    if let Some(at) = app.color_dialogs.pickers.iter().position(|open| open.id == id) {
        let retired = app.color_dialogs.pickers.remove(at);
        if retired.target.in_active_document(app) {
            let _ = app.session.cancel_interaction();
        }
    }
    app.color_dialogs.pickers.push(Open {
        id,
        target,
        start,
        unchanged,
        swatch_deleted: None,
        detached: HashMap::new(),
        start_model: None,
        preview: LivePreview::default(),
        view,
        row: None,
        lights: None,
        canvas,
        drawing,
        profiles,
        through,
    });
    Ok(Value::Null)
}

/// The Color Picker with `key` on `color`, with the eyedropper, the gamut warning and, when `cmyk` is set, the
/// document's CMYK inks. The caller supplies the swatch view. `inks`: the profiles of the
/// document the picker edits when that is not the front document; it shows a CMYK color, tests the
/// gamut and fills the CMYK fields through them. `None`: the active profiles.
/// A CMYK color shows its inks in the CMYK fields in an RGB document too, through the CMYK profile of `inks` when
/// given, else the active one (the built-in coated CMYK when that profile has no converter).
fn picker(app: &VectorcraftApp, key: &str, color: &Color, cmyk: bool, inks: Option<&Arc<cms::Cms>>) -> ColorPickerDialog {
    let converter = fields_cmyk(color, cmyk, inks);
    let dialog = ColorPickerDialog::new(key, tl!("Color Picker"), opening_srgba(color, converter.as_ref(), inks))
        .eyedropper(true)
        .add_to_swatches(false)
        .gamut(inks.map_or_else(|| gamut(app), |i| gamut_of(i.clone())))
        .working_rgb(WorkingRgb);
    in_own_model(dialog, color, converter.as_ref())
}

/// The converter a picker's CMYK fields show `color` through: the CMYK profile of `inks` whenever given, else the
/// active one with `cmyk` (a CMYK document) or a CMYK `color`. `None`: the picker's built-in coated CMYK, also when the
/// profile has no converter.
fn fields_cmyk(color: &Color, cmyk: bool, inks: Option<&Arc<cms::Cms>>) -> Option<CmykConverter> {
    picker_cmyk(cmyk || matches!(color, Color::Cmyk { .. }), inks).and_then(|cms| working_cmyk(&cms))
}

/// `dialog` with its CMYK fields converting through `converter`, and with a CMYK or Lab `color`'s own values in its
/// fields, so they show the inks or Lab values as stored rather than what the sRGB color converts back to.
fn in_own_model(mut dialog: ColorPickerDialog, color: &Color, converter: Option<&CmykConverter>) -> ColorPickerDialog {
    if let Some(converter) = converter {
        dialog = dialog.cmyk(converter);
    }
    if matches!(color, Color::Cmyk { .. } | Color::Lab { .. }) {
        dialog = dialog.kept(model_values(color));
    }
    dialog
}

/// The display sRGB a picker opens `color` on. A CMYK color is its inks through `converter`, the picker's own CMYK
/// fields' converter (the built-in coated CMYK when `None`), so the fields show the inks as stored rather than the inks
/// that color converts back to; anything else is [`srgba_in`].
fn opening_srgba(color: &Color, converter: Option<&CmykConverter>, inks: Option<&Arc<cms::Cms>>) -> Srgba {
    match color {
        Color::Cmyk { c, m, y, k } => {
            let converter = match converter {
                Some(converter) => converter,
                None => CmykConverter::coated(),
            };
            let [r, g, b] = converter.to_srgb([*c, *m, *y, *k]);
            Srgba::rgb(r, g, b)
        }
        _ => srgba_in(color, inks),
    }
}

/// The color a picker opened with, which its OK and preview compare against.
fn opened_on(dialog: &ColorPickerDialog, color: &Color) -> Srgba {
    dialog.opening().map_or_else(|| srgba(color), |picked| picked.color)
}

/// The color-management context whose CMYK profile the picker's CMYK fields convert through: `inks`
/// whenever given, in an RGB document too, else the active profiles in a CMYK document (`cmyk`).
/// `None`: the picker's built-in coated CMYK.
fn picker_cmyk(cmyk: bool, inks: Option<&Arc<cms::Cms>>) -> Option<Arc<cms::Cms>> {
    inks.cloned().or_else(|| cmyk.then(cms::active))
}

/// `dialog`, a picker of the active document, with the Color Swatches view of that document, whose profiles are
/// `profiles`; with what the view lists, and what [`follow_new_profiles`] updates once the profiles change. `cmyk`: a CMYK
/// document; `own_fields`: the CMYK fields convert through the document's CMYK profile; `preview`: how the view draws the
/// swatches over a CMYK document.
fn with_followed_swatches(
    app: &VectorcraftApp,
    dialog: ColorPickerDialog,
    profiles: &OwnerProfiles,
    cmyk: bool,
    own_fields: bool,
    preview: SwatchPreview,
) -> (ColorPickerDialog, ViewSwatches, Option<ShownThrough>) {
    let inks = profiles.last_known();
    let (swatches, view) = swatch_view_of(app, app.session.active().map(|st| st.doc.as_ref()), None, true);
    let dialog = with_swatches(drawn_in_print(dialog, &swatches, &view, cmyk, inks.as_ref(), preview.clone()), swatches, &view);
    let through = inks.as_deref().map(|inks| ShownThrough::new(inks, own_fields, cmyk, preview));
    (dialog, view, through)
}

/// Opens the Color Picker for the color row `row` of a panel, on the color of its `request`. It previews nothing; OK sets
/// the row's color ([`answer_color`]).
pub(crate) fn open_for_panel(app: &mut VectorcraftApp, request: ColorRequest, row: ColorRow) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some((document, reverts, cmyk)) = app.session.active().map(|st| (st.uid, st.reverts, st.doc.color_mode == ColorMode::Cmyk)) else {
        return;
    };
    let profiles = OwnerProfiles::of_active(app);
    let dialog = ColorPickerDialog::from_request(request)
        .eyedropper(true)
        .add_to_swatches(false)
        .gamut(profiles.gamut())
        .working_rgb(OwnerRgb(profiles.clone()));
    let dialog = with_fields_in(dialog, &profiles.last_known().unwrap_or_else(cms::active));
    let (mut dialog, view, through) = with_followed_swatches(app, dialog, &profiles, cmyk, true, SwatchPreview::Picker);
    let start = dialog.opening().map_or(Srgba::rgb(1.0, 1.0, 1.0), |picked| picked.color);
    let canvas = CanvasSample::opening(app);
    if let Some(canvas) = &canvas {
        dialog = dialog.canvas(canvas.id);
    }
    let id = dialogs.with(|h| h.open(dialog));
    app.color_dialogs.pickers.retain(|o| o.id != id);
    app.color_dialogs.pickers.push(Open {
        id,
        target: Target::Panel { document, reverts, row },
        start,
        unchanged: Unchanged::Write,
        swatch_deleted: None,
        detached: HashMap::new(),
        start_model: None,
        preview: LivePreview::default(),
        view,
        row: None,
        lights: None,
        canvas,
        drawing: Some(document),
        profiles,
        through,
    });
}

/// Opens the Color Picker a running script's `app.showColorPicker` waits at, on `color`, over the
/// script's ScriptUI dialog when a handler of that dialog called it; `cmyk`:
/// the run's own active document is in CMYK, which the session does not show between slices;
/// `profiles`: the RGB and CMYK profiles that document is assigned, which OK converts the pick through. It
/// previews nothing; its OK and Cancel answer the run ([`finish`]).
pub(crate) fn open_for_script(
    app: &mut VectorcraftApp,
    color: Color,
    cmyk: bool,
    profiles: (Option<String>, Option<String>),
    doc: Option<&Document>,
) {
    // The given colour's own values, so that OK can tell an untouched pick from another model's.
    // The Only Web Colors setting of earlier pickers is not recalled, so the colour opens as given.
    let inks = script_inks(&profiles);
    let (swatches, view) = swatch_view_of(app, doc, Some(inks.as_ref()), true);
    let dialog = picker(app, SCRIPT_KEY, &color, cmyk, Some(&inks)).kept(model_values(&color)).web_colors_remembered(false);
    let dialog = with_swatches(drawn_in_print(dialog, &swatches, &view, cmyk, Some(&inks), SwatchPreview::Native), swatches, &view);
    let start = opened_on(&dialog, &color);
    let Some(id) = super::script_run::open_over_window(app, dialog) else { return };
    app.color_dialogs.pickers.retain(|o| o.id != id);
    let target = Target::Script { color, cmyk, profiles };
    app.color_dialogs.pickers.push(Open {
        id,
        target,
        start,
        unchanged: Unchanged::Write,
        swatch_deleted: None,
        detached: HashMap::new(),
        start_model: None,
        preview: LivePreview::default(),
        view,
        row: None,
        lights: None,
        canvas: None,
        drawing: None,
        profiles: OwnerProfiles::default(),
        through: None,
    });
}

/// The color-management context whose CMYK profile a script's picker shows its CMYK fields in: the
/// script's document assigned `profiles`, which may not be the window's front document.
fn script_inks(profiles: &(Option<String>, Option<String>)) -> Arc<cms::Cms> {
    cms::for_document(profiles.0.as_deref(), profiles.1.as_deref())
}

/// `color` as display sRGB: a CMYK color through the CMYK profile of `inks`, anything else as
/// [`srgba`] shows it. An RGB color keeps the active RGB profile, which the picker's RGB fields
/// ([`WorkingRgb`]) read its channel values in.
fn srgba_in(color: &Color, inks: Option<&Arc<cms::Cms>>) -> Srgba {
    match (inks, color) {
        (Some(inks), Color::Cmyk { .. }) => {
            let [r, g, b] = inks.display_rgb(color);
            Srgba::rgb(r, g, b)
        }
        _ => srgba(color),
    }
}

/// The key of the Color Picker a script opens.
pub(crate) const SCRIPT_KEY: &str = "script";

/// The id of the Color Picker a running script waits at, while it is open or its answer is not
/// yet given.
pub(crate) fn script_picker(app: &VectorcraftApp) -> Option<DialogId> {
    app.color_dialogs.pickers.iter().find(|o| matches!(o.target, Target::Script { .. })).map(|o| o.id)
}

/// Closes the script's Color Picker once the run no longer waits at it, and drops its answer. A
/// screen pick the picker started ends with it; a pick another owner started keeps running.
pub(crate) fn forget_script(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(id) = script_picker(app) else { return };
    app.color_dialogs.pickers.retain(|o| o.id != id);
    screen_color::cancel_for(app, ctx, owner(id));
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|h| {
            h.cancel_by_id(ctx, id);
            let _ = h.take_by_id::<ColorPickerDialog>(id);
        });
    }
}

/// The reason `ui.dialog.confirm` with `params` fails, when it would confirm a picker whose Recolor Artwork row or
/// Effect Gallery layer no longer takes the color ([`answer_problem`]), or whose 3D dialog's lights or panel's color row
/// changed since the picker opened. The picker stays open.
pub(crate) fn check_confirm(app: &VectorcraftApp, host: &craft::ui::dialog::DialogHost, params: &Value) -> Result<(), String> {
    let Ok(id) = craft::automation::dialogs::dialog_id(host, params) else { return Ok(()) };
    let Some(open) = app.color_dialogs.pickers.iter().find(|open| open.id == id) else { return Ok(()) };
    if let Target::Answer { parent, key } = &open.target
        && let Some(reason) = answer_problem(host, *parent, key, open.row.as_ref())
    {
        return Err(reason);
    }
    if let Target::Answer { parent, key } = &open.target
        && super::revolve::LIGHT_PICKS.contains(&key.as_str())
        && (open.lights.is_none() || super::revolve::picked_lights(host, *parent, key) != open.lights)
    {
        return Err(light_answer_refusal(open.lights.as_ref()));
    }
    if let Target::Panel { row, .. } = &open.target
        && let Some(problem) = open.target.document_problem(app).or_else(|| row.problem(app))
    {
        return Err(problem.to_owned());
    }
    Ok(())
}

/// Why the dialog `parent` no longer takes a picked color for `key`: its Recolor Artwork row is not `row` any more, or
/// the Effect Gallery layer that asked was deleted, replaced with the stack or took another filter. `None` while it
/// takes the color.
fn answer_problem(host: &craft::ui::dialog::DialogHost, parent: DialogId, key: &str, row: Option<&Value>) -> Option<String> {
    if row.is_some() && super::recolor::row_identity_in(host, parent, key).as_ref() != row {
        return Some(rows_changed());
    }
    let gallery = host.get_by_id::<super::effect_gallery::EffectGalleryDialog>(parent)?;
    (!gallery.takes_color()).then(|| tl!("The effect layer changed while the Color Picker was open").to_string())
}

/// Why a picker's OK answers nothing over Recolor Artwork.
pub(super) fn rows_changed() -> String {
    tl!("The Recolor Artwork rows changed while the Color Picker was open").to_string()
}

/// Why a picker's OK answers nothing over a 3D dialog.
fn light_answer_refusal(opened: Option<&Value>) -> String {
    if opened.is_none() {
        tl!("This light can't take a color.").to_string()
    } else {
        tl!("The lights changed while the Color Picker was open. Open it again to continue.").to_string()
    }
}

/// Whether the parent previews swatches for CMYK artwork or CMYK export output.
fn draws_printable_colors(h: &craft::ui::dialog::DialogHost, dialog: &craft::ui::dialog::OpenDialog, cmyk_document: bool) -> bool {
    export_cmyk(h, dialog.id).unwrap_or_else(|| cmyk_document && !screen_dialog(dialog_kind(h, dialog)))
}

/// Whether the export dialog `id` writes CMYK colors with its current options: the one format of a format's own options
/// dialog, the format whose Format Settings show in Export for Screens, or the raster format whose options show in
/// Export As. `None` for any other dialog.
fn export_cmyk(h: &craft::ui::dialog::DialogHost, id: DialogId) -> Option<bool> {
    if let Some(screens) = h.get_by_id::<super::export_for_screens::ExportForScreensDialog>(id) {
        return Some(screens.settings_write_cmyk());
    }
    let dialog = h.get_by_id::<craft::ui::patterns::form_dialogs::HostedParamDialog>(id)?;
    if id == dialog_id(super::export_as::KIND) {
        return super::export_as::inline_cmyk(dialog.fields());
    }
    ["jpgOptions", "tiffOptions", "psdOptions", "bmpOptions", "tgaOptions"]
        .into_iter()
        .any(|kind| id == dialog_id(kind))
        .then(|| dialog.fields().text("colorModel").is_some_and(|model| model.eq_ignore_ascii_case("cmyk")))
}

fn raster_background_preview(profiles: &cms::Cms, shown: Srgba) -> Srgba {
    let as_sample = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() / 255.0;
    let srgb = [shown.r, shown.g, shown.b].map(as_sample);
    let lab = cms::lab::srgb_to_lab(srgb);
    let [c, m, y, k] = profiles.lab_to_cmyk(lab, profiles.settings().intent).map(as_sample);
    let [r, g, b] = profiles.display_rgb(&Color::cmyk(c, m, y, k));
    Srgba::new(r, g, b, shown.a)
}

/// The kind `dialog` is known by: its key, or the kind of a shared dialog that uses a framework key of its own or has
/// no key.
fn dialog_kind<'d>(h: &craft::ui::dialog::DialogHost, dialog: &'d craft::ui::dialog::OpenDialog) -> Option<&'d str> {
    if h.get_by_id::<craft::ui::patterns::form_dialogs::HostedSaveForWeb>(dialog.id).is_some() {
        Some(super::save_for_web::KIND)
    } else if h.get_by_id::<craft::draw::ui::slice::SliceOptionsDialog>(dialog.id).is_some() {
        Some(super::slices::OPTIONS)
    } else {
        dialog.key.as_deref()
    }
}

/// Whether every color of a dialog of `kind` is a screen or web color.
fn screen_dialog(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            super::save_for_web::KIND
                | super::save_for_web::output_settings::KIND
                | "pngOptions"
                | "gifOptions"
                | "png8Options"
                | "webpOptions"
                | "jxlOptions"
                | super::slices::OPTIONS
                | super::navigator_panel_options::KEY
                | super::layer_options::KEY
                | super::document_setup::KIND
                | super::live_paint_bucket::KIND
                | super::live_paint_selection::KIND
                | super::live_paint_gaps::KIND
                | super::shape_builder_options::KIND
                | super::tile_edge_color::KIND,
        )
    )
}

/// The open dialogs that belong to a drawing, each with that drawing's uid, also once it has closed.
fn dialog_owners(app: &VectorcraftApp, dialogs: &craft::ui::shell::WindowDialogs) -> Vec<(DialogId, u64)> {
    [
        dialogs.with(|h| h.get::<super::artboard_options::ArtboardOptionsDialog>().map(super::artboard_options::ArtboardOptionsDialog::owner)),
        app.effect_dialogs.effect.as_ref().and_then(super::effect::Open::owner),
        app.effect_dialogs.halftone.as_ref().map(super::halftone::Open::owner),
        app.effect_dialogs.gallery.as_ref().map(super::effect_gallery::Open::owner),
        app.three_d_dialog.as_ref().and_then(super::three_d::Session::owner),
        app.addon_dialogs.owner(),
        app.command_dialog.owner(),
        app.plugin_dialog.as_ref().and_then(super::plugin::PluginDialog::owner),
    ]
    .into_iter()
    .flatten()
    .chain(app.export_dialogs.raster_owners())
    .chain(app.color_dialogs.bound.iter().map(|bound| (bound.id, bound.owner)))
    .collect()
}

/// Gives the effect dialog, the [`ColorDialogs::bind`] ones and the Color Pickers that belong to a drawing that drawing's
/// profiles. It runs just before the window shows its dialogs, so they draw through a profile the drawing was assigned
/// since the last pass, and in [`pump`].
pub(crate) fn follow_owners(app: &VectorcraftApp) {
    let effect = app.effect_dialogs.effect.as_ref().and_then(|open| Some((open.owner()?.1, &open.cx.profiles)));
    let bound = app.color_dialogs.bound.iter().map(|bound| (bound.owner, &bound.profiles));
    let pickers = app.color_dialogs.pickers.iter().filter_map(|open| Some((open.drawing?, &open.profiles)));
    for (uid, profiles) in effect.into_iter().chain(bound).chain(pickers) {
        let owner = app.session.documents().iter().find(|st| st.uid == uid);
        profiles.follow(owner.map(|st| st.doc.as_ref()));
    }
}

/// The profiles that dialog `id` last had from the drawing it opened on.
fn kept_profiles(app: &VectorcraftApp, id: DialogId) -> Option<Arc<cms::Cms>> {
    let effect = app.effect_dialogs.effect.as_ref().filter(|open| open.id == id).map(|open| &open.cx.profiles);
    let bound = || app.color_dialogs.bound.iter().find(|bound| bound.id == id).map(|bound| &bound.profiles);
    effect.or_else(bound)?.last_known()
}

/// Draws each dialog's printed color rows in the nearest printable colors of its owning document.
/// Dialogs without a recorded owner follow the active document. Screen and web colors draw as picked.
/// The rows keep their values, and their mappings are refreshed when the openings, ownership, owner activity,
/// deciding color modes or assigned profiles, or active or working color settings change.
fn draw_rows_in_print(app: &mut VectorcraftApp, dialogs: &craft::ui::shell::WindowDialogs, ctx: &egui::Context) {
    let openings = dialogs.with(|h| h.openings());
    // A dialog opened again under the same id belongs to the drawing of its new opening.
    app.color_dialogs.bound.retain_mut(|bound| {
        let opening = openings.iter().find(|opening| opening.id == bound.id);
        opening.is_some_and(|opening| *bound.opening.get_or_insert(opening.serial) == opening.serial)
    });
    if openings.is_empty() {
        app.color_dialogs.drawn_rows.clear();
        return;
    }
    let owners = dialog_owners(app, dialogs);
    // Every dialog of a drawing keeps that drawing's profiles, for the pickers it opens once the drawing has closed.
    for &(id, owner) in &owners {
        if app.color_dialogs.bound_to(id).is_none()
            && let Some(opening) = openings.iter().find(|opening| opening.id == id)
            && let Some(st) = app.session.documents().iter().find(|st| st.uid == owner)
        {
            let profiles = OwnerProfiles::new(Some(vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc)));
            app.color_dialogs.bound.push(Bound { id, owner, profiles, opening: Some(opening.serial) });
        }
    }
    let active_color_key = color_key();
    let working_color_key = vectorcraft_render::color_settings_key(&cms::working());
    let active = app.session.active();
    let find_owner = |uid| app.session.documents().iter().find(|st| st.uid == uid);
    let changed = dialogs.with(|h| {
        let keys: Vec<_> = openings
            .into_iter()
            .map(|opening| {
                let owner = owners.iter().find(|(id, _)| *id == opening.id).map(|(_, uid)| *uid);
                let owner_is_active = owner.is_some_and(|uid| active.is_some_and(|st| st.uid == uid));
                let deciding = match owner {
                    Some(uid) if !owner_is_active => find_owner(uid),
                    _ => active,
                };
                let cmyk = deciding.is_some_and(|st| st.doc.color_mode == ColorMode::Cmyk);
                let assigned_profiles = deciding.map(|st| st.doc.color_profiles.clone());
                let export_cmyk = export_cmyk(h, opening.id);
                DrawnRowsKey {
                    serial: opening.serial,
                    owner,
                    owner_is_active,
                    cmyk,
                    export_cmyk,
                    assigned_profiles,
                    color_key: active_color_key,
                    working_color_key,
                }
            })
            .collect();
        if app.color_dialogs.drawn_rows == keys {
            return None;
        }
        for (dialog, key) in h.open_dialogs().into_iter().zip(&keys) {
            let printed = key.export_cmyk.unwrap_or_else(|| key.cmyk && !screen_dialog(dialog_kind(h, &dialog)));
            let drawn = if !printed {
                None
            } else if key.export_cmyk == Some(true) {
                key.owner.and_then(find_owner).or(active).map(|st| -> DrawnColors {
                    let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc);
                    Arc::new(move |shown| raster_background_preview(&profiles, shown))
                })
            } else if let Some(uid) = key.owner {
                find_owner(uid).map(|st| -> DrawnColors {
                    let gamut = gamut_of(super::color_context::ColorContext::new(&st.doc).profiles);
                    Arc::new(move |shown| gamut.nearest(shown).unwrap_or(shown))
                })
            } else {
                Some(PRINTED_ROWS.clone())
            };
            h.drawn_colors(dialog.id, drawn);
        }
        Some(keys)
    });
    let Some(keys) = changed else { return };
    app.color_dialogs.drawn_rows = keys;
    // The dialogs take the new color at their next pass, which this frame has already drawn.
    ctx.request_repaint();
}

/// Shows the inks and swatches of each open picker's drawing again when that drawing's profiles are no longer the ones
/// it shows them through (`edit.assignProfile`, Color Settings): its CMYK fields, the cells of its Color Swatches view,
/// and the printable colors those draw in. The RGB fields and the gamut warning read the profiles as they draw. The
/// colors the picker holds and opened with stay as they are, so OK with nothing changed still keeps the target's color.
fn follow_new_profiles(app: &mut VectorcraftApp, dialogs: &craft::ui::shell::WindowDialogs, ctx: &egui::Context) {
    for open in &mut app.color_dialogs.pickers {
        let (Some(through), Some(profiles)) = (&mut open.through, open.profiles.last_known()) else { continue };
        let key = vectorcraft_render::color_settings_key(&profiles);
        if through.key == key {
            continue;
        }
        through.key = key;
        let view = &open.view;
        dialogs.with(|h| {
            let Some(dialog) = h.get_mut_by_id::<ColorPickerDialog>(open.id) else { return };
            let (picked, fields) = (dialog.picked_swatch(), dialog.json_fields());
            // The dialog takes these only as it is built: it is taken out and put back with everything else it holds.
            let mut shown = std::mem::replace(dialog, ColorPickerDialog::new("", "", Srgba::WHITE));
            if through.fields {
                shown = shown.cmyk(working_cmyk(&profiles).as_ref().unwrap_or_else(|| CmykConverter::coated()));
            }
            let cells = swatch_cells(view, Some(&profiles));
            shown = drawn_in_print(shown, &cells, view, through.printed, Some(&profiles), through.preview.clone());
            *dialog = with_swatches(shown, cells, view);
            // A new view forgets the picked swatch, and marking it again turns to its library.
            if let Some(library) = fields.as_ref().and_then(|fields| fields.get("library"))
                && picked.and_then(|swatch| dialog.restore_swatch(swatch)).is_some()
                && let Err(e) = dialog.set_json_field(ctx, "library", library.clone())
            {
                log::warn!("the Color Picker lost its swatch library: {e}");
            }
        });
        // The picker shows the new colors at its next pass, which this frame has already drawn.
        ctx.request_repaint();
    }
}

/// Once per frame (after the shell pass): opens a picker for each dialog's colour request, previews
/// each open picker's colour on the art, hands it the screen picks, and settles the ones that
/// closed. For a dialog bound to a background document, the child lists that document's swatches in
/// its display colors. The child's fields and gamut warning keep to the dialog's document, also when
/// another one comes in front while it is open or once that document has closed ([`kept_profiles`]).
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    follow_swatch_renames(app);
    let Some(dialogs) = app.dialogs() else { return };
    follow_owners(app);
    draw_rows_in_print(app, &dialogs, ctx);
    follow_new_profiles(app, &dialogs, ctx);
    while let Some((parent, mut request)) = dialogs.with(|h| h.take_color_request()) {
        let key = request.key.clone();
        if super::revolve::LIGHT_PICKS.contains(&key.as_str()) {
            request.title = Some(tl!("Color").into());
        }
        let active = app.session.active();
        let owners = dialog_owners(app, &dialogs);
        let drawing = owners.iter().find(|(id, _)| *id == parent).map(|(_, uid)| *uid);
        let owner = drawing.and_then(|uid| app.session.documents().iter().find(|st| st.uid == uid));
        let closed_owner = drawing.is_some() && owner.is_none();
        let deciding = if drawing.is_some() { owner } else { active };
        let cmyk = deciding.is_some_and(|st| st.doc.color_mode == ColorMode::Cmyk);
        let profiles = deciding.map(|st| vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc));
        let background = owner.is_some_and(|st| active.is_none_or(|front| front.uid != st.uid));
        let kept = if closed_owner { kept_profiles(app, parent) } else { None };
        let own_profiles = OwnerProfiles::new(profiles.as_ref().filter(|_| owner.is_some()).or(kept.as_ref()).cloned());
        // The picker reads the colors of the dialog's drawing through that drawing's profiles, in front or not. Over a
        // dialog with no drawing of its own it reads a CMYK document in front, as its own pickers do.
        let inks = own_profiles.last_known().or_else(|| profiles.clone().filter(|_| cmyk));
        // A Recolor Artwork row's color opens in its own model, as the picker opened on its own does: a CMYK row shows
        // its inks in the CMYK fields, and a CMYK document's row converts through the document's CMYK profile.
        let own = super::recolor::row_color(&dialogs, parent, &key).map(|color| {
            let converter = fields_cmyk(&color, cmyk, inks.as_ref());
            // The picker's RGB fields read the owner's RGB profile, so the color opens through it.
            let opening = || opening_srgba(&color, converter.as_ref(), inks.as_ref());
            request.color = Some(inks.clone().map_or_else(opening, |profiles| cms::with_active(profiles, opening)));
            (color, converter)
        });
        let over_recolor = super::recolor::is_recolor(&dialogs, parent);
        let doc = deciding.map(|st| match &st.interaction {
            Some(it) if over_recolor && !background => it.doc.as_ref(),
            _ => st.doc.as_ref(),
        });
        let (swatches, view) = swatch_view_of(app, doc, inks.as_deref(), !closed_owner);
        let library = super::recolor::limit_to(&dialogs, parent).and_then(|limit| view.iter().position(|(key, ..)| *key == limit));
        let (printed, export) = dialogs.with(|h| {
            let open = h.open_dialogs();
            let printed = open.iter().find(|dialog| dialog.id == parent).map_or(cmyk, |dialog| {
                draws_printable_colors(h, dialog, cmyk)
                    && (dialog_kind(h, dialog) != Some(super::artboard_options::KIND) || key != super::artboard_options::GUIDE_LABEL)
            });
            (printed, export_cmyk(h, parent).is_some())
        });
        let mut child = ColorPickerDialog::from_request(request)
            .eyedropper(true)
            .add_to_swatches(false)
            .gamut(own_profiles.gamut())
            .working_rgb(OwnerRgb(own_profiles.clone()));
        // A Recolor Artwork row brings a converter of its own.
        if own.is_none() {
            child = with_fields_in(child, &inks.clone().or_else(|| profiles.clone()).unwrap_or_else(cms::active));
        }
        let dimension = dialogs.with(|h| h.get_by_id::<super::dimension::DimensionDialog>(parent).is_some());
        let preview = match (over_recolor, export, dimension) {
            (true, _, _) => SwatchPreview::Recolor,
            (_, true, _) => SwatchPreview::Raster,
            (_, _, true) => SwatchPreview::Dimension(None),
            _ => SwatchPreview::Picker,
        };
        let printed = printed && !closed_owner;
        let through = drawing.and(inks.as_deref()).map(|inks| ShownThrough::new(inks, true, printed, preview.clone()));
        child = with_swatches(drawn_in_print(child, &swatches, &view, printed, profiles.as_ref(), preview), swatches, &view);
        // A row picked from a swatch has that swatch marked again, while the row's colour is its colour.
        let row_swatch = super::recolor::row_swatch_of(&dialogs, parent, &key)
            .and_then(|(name, lib, to)| view_place(app, &view, &name, &lib, &to))
            .filter(|p| picked_row_swatch(app, &view, *p).flatten().is_some());
        if let Some((color, converter)) = &own {
            child = in_own_model(child, color, converter.as_ref());
        }
        let start = child.opening().map_or(Srgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, |picked| picked.color);
        let canvas = CanvasSample::opening(app);
        if let Some(canvas) = &canvas {
            child = child.canvas(canvas.id);
        }
        let row = super::recolor::row_identity(&dialogs, parent, &key);
        let lights = dialogs.with(|h| super::revolve::picked_lights(h, parent, &key));
        let id = dialogs.with(|h| h.open_child(child, parent));
        // Over Recolor Artwork, the swatches view shows the library that Limit to Library limits to.
        if let Some(i) = library
            && let Err(e) = dialogs.with(|h| h.set_json_field(ctx, id, "library", json!(i)))
        {
            app.status(e);
        }
        // A picker set to a layout without the swatches view refuses the mark and keeps the colour. A
        // swatch of another library than the one Limit to Library limits to is not marked, so the
        // view keeps showing that library.
        if let Some(p) = row_swatch.filter(|p| library.is_none_or(|i| p.library == i)) {
            let _ = dialogs.with(|h| h.get_mut_by_id::<ColorPickerDialog>(id).and_then(|d| d.restore_swatch(p)));
        }
        app.color_dialogs.pickers.push(Open {
            id,
            target: Target::Answer { parent, key },
            start,
            unchanged: Unchanged::Write,
            swatch_deleted: None,
            detached: HashMap::new(),
            start_model: own.as_ref().map(|(color, _)| model_values(color)),
            preview: LivePreview::default(),
            view,
            row,
            lights,
            canvas,
            drawing,
            profiles: own_profiles,
            through,
        });
    }
    let busy = app.screen_pick.busy();
    let mut pickers = std::mem::take(&mut app.color_dialogs.pickers);
    pickers.retain_mut(|open| settle(app, ctx, &dialogs, open, busy));
    // A picker opened meanwhile by a command the pass ran.
    pickers.append(&mut app.color_dialogs.pickers);
    app.color_dialogs.pickers = pickers;
}

/// One picker's pass; `false` when it has closed and its record can go.
fn settle(app: &mut VectorcraftApp, ctx: &egui::Context, dialogs: &craft::ui::shell::WindowDialogs, open: &mut Open, busy: bool) -> bool {
    let live = dialogs.with(|h| {
        h.get_mut_by_id::<ColorPickerDialog>(open.id).map(|d| {
            d.screen_busy(busy);
            if let Some(canvas) = &mut open.canvas
                && let Some(request) = d.requests().take_eyedropper()
            {
                canvas.request = Some(request.key);
            }
            // A row's opening is settled on the picker's first pass, when it restores Only Web
            // Colors. Keep native opening values separately so an actual CMYK or Lab edit still applies.
            if open.row.is_some()
                && let Some(opening) = d.opening()
            {
                open.start = opening.color;
            }
            (d.current(), d.picked_swatch(), d.take_screen_pick())
        })
    });
    let Some((current, swatch, gesture)) = live else {
        screen_color::cancel_for(app, ctx, owner(open.id));
        let result = dialogs.with(|h| h.take_by_id::<ColorPickerDialog>(open.id));
        finish(app, ctx, dialogs, open, result);
        return false;
    };
    let held = gesture.and_then(|g| screen_color::hold(app, ctx, owner(open.id), g));
    let sampled = held.or_else(|| screen_color::take(app, ctx, owner(open.id)));
    let shown = match sampled {
        Some(color) => {
            let picked = PickedColor::rgb(color);
            dialogs.with(|h| h.get_mut_by_id::<ColorPickerDialog>(open.id).map(|d| d.set_color(picked)));
            Some((picked, None))
        }
        None => current.map(|picked| (picked, swatch.and_then(|at| swatch_color(&open.view, at)))),
    };
    if let Some((picked, swatch)) = shown {
        preview(app, open, &picked, swatch);
    }
    true
}

/// Which top picker owns this canvas's primary gesture, even if there is currently no sample to return.
pub(crate) fn canvas_picker(app: &VectorcraftApp, canvas: egui::Id) -> Option<DialogId> {
    let mut candidates = app.color_dialogs.pickers.iter().filter(|open| open.canvas.as_ref().is_some_and(|c| c.id == canvas)).peekable();
    candidates.peek()?;
    let dialogs = app.dialogs()?;
    dialogs.with(|host| candidates.find(|open| host.stack().is_top(open.id)).map(|open| open.id))
}

/// The live request, scoped to the canvas and document the picker opened on.
pub(crate) fn canvas_request(app: &VectorcraftApp, id: DialogId) -> Option<&str> {
    let canvas = app.color_dialogs.pickers.iter().find(|open| open.id == id)?.canvas.as_ref()?;
    let st = app.session.active()?;
    if (st.uid, st.reverts) != (canvas.document, canvas.reverts) || app.screen_pick.busy() {
        return None;
    }
    canvas.request.as_deref()
}

pub(crate) fn answer_canvas_pick(app: &VectorcraftApp, id: DialogId, color: Srgba) {
    if let (Some(key), Some(dialogs)) = (canvas_request(app, id), app.dialogs()) {
        dialogs.with(|host| {
            if host.stack().is_top(id)
                && let Some(dialog) = host.get_mut_by_id::<ColorPickerDialog>(id)
            {
                dialog.requests().answer_eyedropper(key, color);
            }
        });
    }
}

/// What a closed picker did: OK writes its colour, Cancel puts the art back.
fn finish(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    dialogs: &craft::ui::shell::WindowDialogs,
    open: &mut Open,
    result: Option<DialogResult<craft::color_ui::ui::ColorPickerResult>>,
) {
    // Switching or restoring a drawing ends the preview belonging to its old contents.
    if let Some(reason) = open.target.document_problem(app) {
        if matches!(result, Some(DialogResult::Ok(_))) {
            app.status(reason);
        }
        return;
    }
    let preview = std::mem::take(&mut open.preview);
    // A gradient picker whose proxy row changed writes nothing, but its live preview is still rolled
    // back, as Cancel always does (and as OK does here, since it cannot apply).
    if let Some(reason) = open.target.paint_row_problem(app) {
        if matches!(result, Some(DialogResult::Ok(_))) {
            app.status(reason);
        }
        preview.cancel(app);
        return;
    }
    match (result, &open.target) {
        (Some(DialogResult::Ok(r)), Target::Answer { parent, key }) => {
            // A row or effect layer that changed under the picker (`ui.dialog.set`) takes no answer.
            if let Some(reason) = dialogs.with(|h| answer_problem(h, *parent, key, open.row.as_ref())) {
                app.status(reason);
                return;
            }
            if super::revolve::LIGHT_PICKS.contains(&key.as_str()) {
                if dialogs.with(|h| super::revolve::answer_light_color(h, *parent, key, open.lights.as_ref(), r.picked.color)).is_some() {
                    ctx.request_repaint();
                } else {
                    app.status(light_answer_refusal(open.lights.as_ref()));
                }
                return;
            }
            // Native edits can have identical clipped display colors. RGB Reset has no native values
            // and still returns to the opening row without rebuilding or clamping its color.
            let native = r.picked.model.as_ref().filter(|v| matches!(v.model, "cmyk" | "lab"));
            let unchanged = r.picked.color == open.start && native.is_none_or(|values| Some(*values) == open.start_model);
            if r.swatch.is_none() && unchanged && super::recolor::is_recolor(dialogs, *parent) {
                return;
            }
            // Over Recolor Artwork, a colour picked from a swatch carries the swatch to the row.
            if super::recolor::is_recolor(dialogs, *parent)
                && let Some(swatch) = r.swatch.and_then(|p| picked_row_swatch(app, &open.view, p))
            {
                super::recolor::answer_swatch(dialogs, *parent, key, swatch);
            }
            // The pump applies the answer later; it drops it when the row changed in between.
            super::recolor::answer_row(dialogs, *parent, open.row.clone());
            // CMYK inks or Lab values in the fields, and the CMYK, gray or Lab values of a picked swatch, reach the row as
            // they stand, not converted through sRGB.
            let typed = || r.picked.model.as_ref().filter(|v| matches!(v.model, "cmyk" | "lab")).map(|_| picked_color(&r.picked));
            let own = r.swatch.and_then(|at| swatch_color(&open.view, at)).map_or_else(typed, |c| (!matches!(c, Color::Rgb { .. })).then_some(c));
            if let Some(own) = own {
                super::recolor::answer_model(dialogs, *parent, key, own);
            }
            if !super::save_for_web::take_palette_pick(app, *parent, key, open.start, r.picked.color) {
                dialogs.with(|h| h.answer_color(*parent, key, r.picked.color));
            }
        }
        // OK on the colour it opened with, in the model it opened with, gives that colour back.
        // Between slices the window's front document sets the active profiles; the pick converts
        // through the profiles of the script's document instead.
        (Some(DialogResult::Ok(r)), Target::Script { color: given, cmyk, profiles }) => {
            let untouched = r.picked.color == open.start && r.picked.model == Some(model_values(given));
            let picked = match r.swatch.and_then(|at| swatch_color(&open.view, at)) {
                Some(color @ Color::Rgb { .. }) if *cmyk => {
                    let own = cms::for_document(profiles.0.as_deref(), profiles.1.as_deref());
                    cms::with_active(own, || in_model(true, color))
                }
                Some(color) => color,
                None if untouched => *given,
                None => script_pick(&r.picked, *cmyk, profiles),
            };
            app.session.script_answer(DialogAnswer::ColorPicker(Some(picked)));
        }
        (_, Target::Script { .. }) => {
            app.session.script_answer(DialogAnswer::ColorPicker(None));
        }
        (Some(DialogResult::Ok(r)), Target::Panel { row, .. }) => {
            if let Err(e) = answer_color(app, row, r.picked.color) {
                app.status(e);
            }
        }
        (Some(DialogResult::Ok(r)), _) => {
            if let Target::SearchReplace { row_id, is_replace, .. } = open.target {
                use crate::color_fields::{ColorField, picked_elsewhere};
                // The field has its color with OK, also when that is the one the picker opened on.
                picked_elsewhere(app, ColorField::SearchReplace { row: row_id, replace: is_replace });
                // It keeps the link to a swatch of the document and the values of a library's.
                if let Some(pick) = r.swatch.and_then(|picked| swatch_pick(app, open, picked)) {
                    crate::panels::search_replace::set_color(app, row_id, is_replace, pick);
                    return;
                }
            }
            let swatch = r.swatch.and_then(|at| swatch_color(&open.view, at));
            if let Err(e) = commit(app, open, preview, &r.picked, swatch) {
                app.status(e);
            }
        }
        _ => preview.cancel(app),
    }
}

/// Scope a gradient command to the proxy's owning node and appearance row when present.
fn set_owner(params: &mut Value, owner: Option<(NodeId, Option<usize>)>, type_paths: bool) {
    if let Some((id, item)) = owner {
        // Frame edits use the selection.
        if !type_paths {
            params["ids"] = json!([id.0]);
        }
        if let Some(item) = item {
            params["item"] = json!(item);
        }
    }
}

/// Current stops of the gradient targeted by the picker, so edits to other stops while the picker
/// is open are preserved on preview and OK.
fn current_gradient_stops(app: &VectorcraftApp, stroke: bool, owner: Option<(NodeId, Option<usize>)>, type_paths: bool) -> Option<Vec<GradientStop>> {
    let paint = owner
        .filter(|_| !type_paths)
        .and_then(|(id, item)| app.session.active()?.doc.node(id)?.proxy_paint_only(stroke, item).cloned())
        .unwrap_or_else(|| {
            let (f, s) = crate::panels::current_paints(app);
            if stroke { s } else { f }
        });
    match paint {
        Paint::Gradient(g) if !g.gradient.stops.is_empty() && (owner.is_none() || g.gradient.kind != GradientKind::Freeform) => {
            Some(g.gradient.stops)
        }
        _ => None,
    }
}

/// The current stops of each gradient that the picker recolors, excluding midpoints.
fn stops_at(
    app: &VectorcraftApp,
    stroke: bool,
    owner: Option<(NodeId, Option<usize>)>,
    type_paths: bool,
    characters: bool,
    defaults_only: bool,
    index: usize,
) -> RunSnapshots<StopLook> {
    let params = stop_color_params(app, stroke, owner, characters, defaults_only, index);
    let matcher = app.session.stop_matcher(&params);
    let looks = |stops: &[GradientStop]| {
        let partner = match &matcher {
            Some(matcher) => matcher.matches(stops).get(index).copied().flatten(),
            None => Some(index),
        };
        stops
            .iter()
            .enumerate()
            .map(|(i, stop)| StopLook {
                offset: stop.offset,
                paint: (stop.color, stop.opacity, stop.swatch.clone(), stop.tint, stop.plates),
                recolors: partner == Some(i),
            })
            .collect()
    };
    let paint_looks = |paint: &Paint| match paint {
        Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform => looks(&g.gradient.stops),
        _ => vec![],
    };
    if characters {
        return app.session.proxy_character_paints(stroke).into_iter().map(|(id, byte, paint)| ((id, byte), paint_looks(paint))).collect();
    }
    if type_paths && owner.is_some() {
        return app.session.proxy_type_path_paints(stroke).into_iter().map(|(id, paint)| ((id, 0), paint_looks(&paint))).collect();
    }
    let shown = looks(&current_gradient_stops(app, stroke, owner, type_paths).unwrap_or_default());
    let mut runs = BTreeMap::from([(OBJECT_RUN, shown)]);
    if owner.is_some() {
        // The color also goes to the gradients of the other selected objects.
        runs.extend(app.session.proxy_object_paints(stroke).into_iter().map(|(id, byte, paint)| ((id, byte), paint_looks(paint))));
    }
    runs
}

/// Match both sets of starts so a run can split or merge during a preview.
fn runs_replaced<T>(then: &RunSnapshots<T>, now: &RunSnapshots<T>, replaced: impl Fn(&[T], &[T]) -> bool) -> bool {
    then.iter().any(|(&start, before)| replaced(before, run_at(now, start))) || now.iter().any(|(&start, after)| replaced(run_at(then, start), after))
}

/// The values of the run of an object that the byte of `start` is in.
fn run_at<T>(runs: &RunSnapshots<T>, (id, byte): (NodeId, usize)) -> &[T] {
    runs.range((id, 0)..=(id, byte)).next_back().map(|(_, values)| values.as_slice()).unwrap_or_default()
}

/// Where the runs of each type object in `runs` start in the document without the preview on show. Of a type object in
/// which the picker edits `characters`, only the starts between these.
fn starts_without_preview(app: &VectorcraftApp, runs: &RunSnapshots<StopLook>, characters: Characters) -> BTreeMap<NodeId, Vec<usize>> {
    let Some(st) = app.session.active() else { return BTreeMap::new() };
    let doc = st.history_document();
    let edited = |start: &usize| characters.is_none_or(|(_, from, to, story)| story || (from < *start && *start < to));
    let starts = |id| -> Option<Vec<usize>> {
        let NodeKind::Text(text) = &doc.node(id)?.kind else { return None };
        let starts = text.runs.iter().scan(0, |end, run| Some(std::mem::replace(end, *end + run.text.len())));
        Some(starts.filter(edited).collect())
    };
    let ids: BTreeSet<NodeId> = runs.keys().map(|(id, _)| *id).collect();
    ids.into_iter().filter_map(|id| Some((id, starts(id)?))).collect()
}

/// Whether [`stop_replaced`] finds another stop in a run of `now`, except in a run that [`merged_by_color`]. `previewed`: the
/// runs start where they did in the document without the preview. Each preview and the OK run on that document, so a run
/// then still has the picker's stop that it had in `then`.
fn stop_runs_replaced(then: &RunSnapshots<StopLook>, now: &RunSnapshots<StopLook>, previewed: bool) -> bool {
    let opened;
    let now = if !previewed || then.keys().eq(now.keys()) {
        now
    } else {
        opened = with_flags_of(then, now);
        &opened
    };
    let kept = then.iter().filter(|(start, before)| now.contains_key(*start) || !merged_by_color(before, run_at(now, **start), previewed));
    runs_replaced(&kept.map(|(start, before)| (*start, before.clone())).collect(), now, stop_replaced)
}

/// The runs `now` with the flag of each run on the stop at the index that has it in `then`. Runs that start at other places
/// are matched anew, which can give a run a stop that goes with the picker's although it had none.
fn with_flags_of(then: &RunSnapshots<StopLook>, now: &RunSnapshots<StopLook>) -> RunSnapshots<StopLook> {
    let flagged = |start, stops: &[StopLook]| {
        let index = run_at(then, start).iter().position(|stop| stop.recolors);
        stops.iter().enumerate().map(|(i, stop)| StopLook { recolors: index == Some(i), ..stop.clone() }).collect()
    };
    now.iter().map(|(start, stops)| (*start, flagged(*start, stops))).collect()
}

/// Whether a run with the stops `then` looks like `now`, the run that it is now part of, once its flagged stop takes the color
/// of the flagged stop of `now`. The two flagged stops can have different indices. In a run `now` without a flagged stop,
/// the stop at the index of the one that `then` flags has the picker's color when the runs are `previewed`
/// ([`stop_runs_replaced`]).
fn merged_by_color(then: &[StopLook], now: &[StopLook], previewed: bool) -> bool {
    let picked = now.iter().find(|stop| stop.recolors).map(|stop| &stop.paint);
    then.len() == now.len()
        && then.iter().zip(now).all(|(old, new)| {
            let mut paint = old.paint.clone();
            if let Some(picked) = picked.or(previewed.then_some(&new.paint)).filter(|_| old.recolors) {
                paint = picked.clone();
                // The edit of the color keeps the opacity of each stop.
                paint.1 = old.paint.1;
            }
            old.offset == new.offset && paint == new.paint
        })
}

/// Detect another index or offset of the stop that the picker recolors, a change in the number of stops at that offset, or
/// another stop's look taking its index.
fn stop_replaced(then: &[StopLook], now: &[StopLook]) -> bool {
    let flagged = |stops: &[StopLook]| stops.iter().position(|stop| stop.recolors);
    let (before, after) = (flagged(then), flagged(now));
    if before != after {
        return true;
    }
    let Some(index) = before else { return false };
    let (old, new) = (&then[index], &now[index]);
    let count_at_offset = |stops: &[StopLook]| stops.iter().filter(|stop| stop.offset == new.offset).count();
    old.offset != new.offset
        || count_at_offset(now) != count_at_offset(then)
        || (old.paint != new.paint
            && then
                .iter()
                .enumerate()
                .any(|(j, previous)| j != index && previous.paint == new.paint && now.get(j).is_none_or(|current| current.paint != new.paint)))
}

/// Where the points of each freeform gradient that the picker recolors are in the document: the one behind the fill or
/// stroke proxy and those of the other selected objects. Empty for paints without points, and for an object of a symbol
/// instance, whose points are in the symbol's coordinates. With `tag`, only the point that one edit added to each gradient
/// with that tag, which can have another index in each.
fn points_at(app: &VectorcraftApp, stroke: bool, owner: Option<(NodeId, Option<usize>)>, characters: bool, tag: Option<u64>) -> RunSnapshots<Point> {
    let positions = |freeform: Option<vectorcraft_color::Freeform>| -> Vec<Point> {
        let points = freeform.map(|f| f.points).unwrap_or_default();
        points.iter().filter(|point| tag.is_none_or(|tag| point.selection_tag == tag)).map(|point| point.at).collect()
    };
    if characters {
        return app.session.proxy_character_freeforms(stroke).into_iter().map(|(id, byte, f)| ((id, byte), positions(f))).collect();
    }
    if !selected_type_paths(app).is_empty() {
        return app.session.proxy_type_path_freeforms(stroke).into_iter().map(|(id, f)| ((id, 0), positions(f))).collect();
    }
    let freeform = match owner.zip(app.session.active()) {
        Some(((id, item), st)) if !st.selection.is_type_paths() => st.doc.node(id).and_then(|node| node.proxy_freeform(stroke, item)),
        _ => app.session.proxy_freeform(stroke),
    };
    let mut runs = BTreeMap::from([(OBJECT_RUN, positions(freeform.map(|(f, _)| f)))]);
    if owner.is_some() {
        runs.extend(app.session.proxy_object_freeforms(stroke).into_iter().map(|(id, byte, f)| ((id, byte), positions(f))));
    }
    runs
}

/// Whether another freeform point may have taken this index: points were removed, or the points are placed as if
/// one had been removed and another one added at the end. The last point moved on its own looks the same and counts
/// as replaced. Other moved points, and transformed art, keep theirs.
fn point_replaced(then: &[Point], now: &[Point], index: usize) -> bool {
    if then.len() != now.len() {
        return now.get(index) != then.get(index)
            || now.get(index).is_some_and(|point| now.iter().filter(|p| *p == point).count() < then.iter().filter(|p| *p == point).count());
    }
    if index >= then.len() {
        return false;
    }
    let delta = now[0] - then[0];
    let alike = then.iter().zip(now).all(|(a, b)| (*b - *a - delta).hypot() < 1e-6);
    if alike {
        return false;
    }
    let d = then.iter().zip(now).take(index).take_while(|(a, b)| a == b).count();
    then[d + 1..] == now[d..now.len() - 1]
}

/// Where the artboard with this id is in the active document now.
fn artboard_index(app: &VectorcraftApp, artboard: u32) -> Option<usize> {
    app.session.active()?.doc.artboards.iter().position(|board| board.id == artboard)
}

/// Whether the picker's edit names the object it opened on. A picker opened on a type object (`characters` false) still
/// edits all of it when some of its characters are selected later. Any other edit goes to the selection.
fn names_whole_type(app: &VectorcraftApp, characters: bool) -> bool {
    !characters && app.session.proxy_text_selection().is_some()
}

/// The params of the `paint.editGradient` that recolors stop `index` of the picker's gradient and the stop that goes with it
/// in each other gradient, still without a color.
fn stop_color_params(
    app: &VectorcraftApp,
    stroke: bool,
    owner: Option<(NodeId, Option<usize>)>,
    characters: bool,
    defaults_only: bool,
    index: usize,
) -> Value {
    let mut params = json!({"stroke": stroke, "stop": {"index": index, "matching": true, "skipFreeform": true}, "keepModel": true});
    if names_whole_type(app, characters) {
        set_owner(&mut params, owner, false);
    }
    if defaults_only {
        params["defaultsOnly"] = json!(true);
    }
    params
}

/// The command that applies colour `c` to the picker's target, and its params. An artboard's picker asks
/// [`Target::paint_row_problem`] first whether the artboard is still there.
fn paint_command(app: &VectorcraftApp, target: &Target, c: Color) -> (&'static str, Value) {
    match target {
        Target::Artboard { artboard, .. } => ("artboard.setProps", json!({ "index": artboard_index(app, *artboard), "color": color_json(&c) })),
        Target::Stroke { .. } => ("paint.setStroke", json!({ "color": color_json(&c) })),
        Target::Fill { .. }
        | Target::Answer { .. }
        | Target::Panel { .. }
        | Target::Script { .. }
        | Target::ActionStudio { .. }
        | Target::SearchReplace { .. } => ("paint.setFill", json!({ "color": color_json(&c) })),
        // Each selected gradient, those of the runs of a whole type object included, recolors the stop of its own that
        // goes with the picker's and keeps its other stops.
        Target::GradientStop { stroke, owner, characters, defaults_only, index, .. } => {
            let mut params = stop_color_params(app, *stroke, *owner, characters.is_some(), *defaults_only, *index);
            params["stop"]["color"] = color_json(&c);
            ("paint.editGradient", params)
        }
        // Each selected freeform gradient that has the point recolors it. The other selected art stays as it is.
        Target::FreeformPoint { stroke, owner, type_paths, characters, index, added, .. } => {
            let mut params = json!({ "color": color_json(&c), "stroke": stroke, "keepModel": true, "skipMissing": true });
            if added.is_none() {
                params["index"] = json!(index);
                let frames = !type_paths.is_empty();
                if frames || names_whole_type(app, characters.is_some()) {
                    set_owner(&mut params, *owner, frames);
                }
            }
            ("paint.freeform.setPoint", params)
        }
    }
}

/// The picked colour as the active document takes it ([`in_model`]).
fn in_document_model(app: &VectorcraftApp, c: Color) -> Color {
    in_model(app.session.active().is_some_and(|s| s.doc.color_mode == ColorMode::Cmyk), c)
}

/// The picked colour as a document takes it: an RGB colour is CMYK in a CMYK document (`cmyk`);
/// CMYK, grey and Lab colours stay as they are.
fn in_model(cmyk: bool, c: Color) -> Color {
    if cmyk && matches!(c, Color::Rgb { .. }) {
        let [cy, m, y, k] = c.to_cmyk_managed(cms::active().settings().intent);
        return Color::cmyk(cy, m, y, k);
    }
    c
}

/// Show the picked colour on the target while the picker is open: each new colour replaces the last
/// preview. Nothing previews until the colour first changes, nor without a selection (the colour
/// then only becomes the default paint, on OK). An artboard shows it with or without a selection.
/// `swatch`: the color of the swatch it was picked from, which previews in its own values.
fn preview(app: &mut VectorcraftApp, open: &mut Open, picked: &PickedColor, swatch: Option<Color>) {
    // A picker over a command dialog only fills a row; the dialog previews it. A panel row or
    // Action Studio entry takes the color on OK. A script's picker only answers the script.
    if matches!(
        open.target,
        Target::Answer { .. }
            | Target::Panel { .. }
            | Target::Script { .. }
            | Target::ActionStudio { .. }
            | Target::SearchReplace { .. }
            | Target::GradientStop { defaults_only: true, .. }
    ) || !open.target.in_active_document(app)
        || open.target.paint_row_problem(app).is_some()
    {
        return;
    }
    let color = swatch.unwrap_or_else(|| picked_color(picked));
    let (cmd, params) = paint_command(app, &open.target, in_document_model(app, color));
    // A swatch that looks like the opening color still previews when its own values differ.
    let untouched = !app.session.in_interaction() && picked.color == open.start && (swatch.is_none() || open.keeps(app, picked, swatch));
    let artboard = matches!(open.target, Target::Artboard { .. });
    let selected = artboard || app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    if untouched || !selected {
        return;
    }
    let label = match open.target {
        Target::Artboard { .. } => "Artboard Options",
        Target::Stroke { .. } => "Stroke Color",
        Target::GradientStop { .. } | Target::FreeformPoint { .. } => "Gradient",
        _ => "Fill Color",
    };
    open.preview.run(app, true, label, cmd, &params);
    // Commands from outside the picker, such as Assign Profile, run as undo steps of their own while the preview shows.
    open.preview.keep_outside_edits(app);
}

/// The solid `paint` as the document has it now: in its swatch's current color while the document
/// has the original swatch, else its own color without the link.
fn current_paint(app: &VectorcraftApp, paint: &Paint, deleted: bool) -> Paint {
    if deleted && let Some(color) = paint.color() {
        return Paint::solid(color);
    }
    match paint {
        Paint::Solid { color, swatch: Some(name), tint } => {
            app.session.active().and_then(|st| st.doc.tint_paint(name, *tint)).unwrap_or_else(|| Paint::solid(*color))
        }
        _ => paint.clone(),
    }
}

/// OK: apply the color to the target, keeping the live preview as one undo step. With the color
/// it opened with, see [`Unchanged`]: a shown preview is rolled back as by Cancel. `swatch`: the color of the
/// swatch it was picked from, which the target takes in its own values, without a link to the swatch.
fn commit(app: &mut VectorcraftApp, open: &Open, preview: LivePreview, picked: &PickedColor, swatch: Option<Color>) -> Result<(), String> {
    let keeps_opened = open.keeps(app, picked, swatch);
    if keeps_opened && matches!(open.target, Target::ActionStudio { .. } | Target::SearchReplace { .. }) {
        return Ok(());
    }
    if keeps_opened {
        if matches!(open.unchanged, Unchanged::Keep(_)) && !app.session.in_interaction() {
            return Ok(());
        }
        preview.clone().cancel(app);
        let keeps = open.target_unchanged(app);
        if let Unchanged::Paint(paint) = &open.unchanged {
            let paint = current_paint(app, paint, open.swatch_deleted.is_some());
            // The selection or its paints are not the ones it opened on: they take the whole paint.
            if !keeps {
                let cmd = if matches!(open.target, Target::Stroke { .. }) { "paint.setStroke" } else { "paint.setFill" };
                preview.commit(app, cmd, swatch_paint_params(&paint))?;
            }
            if let Some(c) = paint.color() {
                crate::panels::color_guide::choose_linked_base(app, c, crate::panels::color_guide::paint_link(&paint));
            }
            return Ok(());
        }
        if keeps {
            return Ok(());
        }
    }
    let c = open.target.takes(app, swatch.unwrap_or_else(|| picked_color(picked)));
    if let Target::SearchReplace { row_id, is_replace, .. } = open.target {
        let pick = crate::color_fields::ColorPick::color(c);
        crate::panels::search_replace::set_color(app, row_id, is_replace, pick);
        return Ok(());
    }
    if let Target::ActionStudio { entry, .. } = open.target {
        let mut params = app
            .session
            .active()
            .and_then(|st| st.action_studio.find_entry(entry))
            .and_then(|e| e.params.as_object().cloned())
            .ok_or_else(|| tl!("The Action Studio entry is no longer available").to_string())?;
        params.remove("swatch");
        params.remove("tint");
        params.remove("none");
        params.insert("color".to_string(), color_json(&c));
        return crate::panels::action_studio::set_color(app, entry, Value::Object(params));
    }
    let (cmd, params) = paint_command(app, &open.target, c);
    preview.commit(app, cmd, params)?;
    // A color picked for the fill or stroke also becomes the Color Guide's base color.
    if !matches!(open.target, Target::Artboard { .. }) {
        crate::panels::color_guide::choose_base(app, c);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
