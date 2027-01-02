//! The VectorCraft engine façade.
//!
//! Every user-visible action is a command with a stable id (`object.group`, `select.same.fillColor`,
//! `shape.rectangle`…) and JSON parameters. The egui UI, the CLI, the control channel and the MCP
//! server all go through [`Session::execute`]. Tools (pointer gestures) are hosted here too and
//! reduce to commands, so every gesture is journaled and replayable.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use vectorcraft_font::{
    components as font_components, design as font_design, feature_io as font_feature_io, formats as font_formats, kerning as font_kerning,
    metadata as font_metadata, opentype as font_opentype, spacing as font_spacing, vertical as font_vertical,
};

pub mod action_art;
pub mod cmd;
pub mod concept_vector;
pub mod file_access;
mod font_audit;
pub mod font_auto_kern;
pub mod font_collection;
pub mod font_export;
mod font_gradients;
mod font_import;
pub use font_import::{FontGlyph, FontNames, FontOutlineBrowse, FontOutlineCoverage, FontOutlineScan};
#[cfg(not(target_arch = "wasm32"))]
pub mod font_install;
pub mod font_letters;
pub mod font_metric_guides;
pub mod font_sample;
pub mod font_specimen;
pub mod inspect;
pub mod journal;
pub mod link_watch;
#[cfg(not(target_arch = "wasm32"))]
pub mod packs;
pub mod plugin_events;
pub mod schemas;
pub mod steps;
pub mod store;
pub mod swatch_state;
mod tooling;
pub mod units;

use std::sync::Arc;

use craft_geom::Affine;
use serde_json::Value;
use vectorcraft_color::{Color, GradientPaint, Paint};
use vectorcraft_doc::{Document, NodeId, NodeKind, Selection};
use vectorcraft_tools::{PaintDefaults, Tool};

pub use cmd::clipboard::{Clipboard, SourceLayer};
pub use cmd::create::{DRAW_INSIDE_NEEDS_TARGET, constrain_click, draw_inside_target, ease_arc_ends};
pub use cmd::distortcmds::{perspective_click, width_point_pair};
pub use cmd::flare::flare_settings;
pub use cmd::gradient::{GradientEditPaints, GradientSelections, StopOwner};
pub use cmd::graph::{GraphTypeSubject, calculated_axes as graph_calculated_axes, graph_type_subject, has_graph_selection};
pub use cmd::params::{check_keys, check_params};
pub use cmd::pathops::{
    HAIRLINE_SLIVER_WIDTH, HAIRLINE_SLIVER_WIDTH_RANGE, LOBE_FALLBACK_WARNING, TRIM_PARAM_COMMANDS, auto_simplify_level, auto_smooth_level,
    can_outline_stroke,
};
pub use cmd::rasterfx::{export_pdf, flatten_raster_effects, flatten_raster_effects_for_print};
pub use cmd::select::{path_fingerprint, storable_selection, stored_path_params, stored_path_step};
pub use cmd::textwrap::TEXT_WRAP_OFFSET_RANGE;
pub use cmd::typecmd::can_create_outlines;
pub use cmd::{CommandInfo, CommandSpec, command_specs, find_command};
pub use cmd::{EyedropperOptions, PathfinderOptions};
pub use cmd::{FONT_REFLOW_SELECTION_WARNING, KEPT_SHAPES, NOT_WRAPPED_AGAIN, PASTE_NOT_CENTERED};
pub use craft_pathops::{SIMPLIFY_LEVEL, SMOOTH_AUTO_LEVEL, simplify_level_tolerance};
pub use interaction::{ARTBOARD_OFF_DRAWING_AREA_ERR, OFF_DRAWING_AREA_ERR};
pub use journal::Journal;
pub use tooling::{ScreenSample, ShownDocument, TEXT_EDIT_OUTSIDE_ONE_FRAME, UiRequest, ViewInfo, smart_guides_active};
/// DWG drawings are converted in a child process: a program calls `dwg::serve_if_asked` first in
/// `main` and `dwg::use_own_worker` at startup.
pub use vectorcraft_cad::dwg;
pub use vectorcraft_doc as doc;
pub use vectorcraft_doc::cancel;
pub use vectorcraft_text::{font_folder_warning_count, font_folder_warnings};
pub use vectorcraft_tools as tools;

/// Coordinates beyond this (points) are rejected: ~1,400 m, far past Illustrator's large canvas.
pub use vectorcraft_doc::MAX_COORD;
const _: () = assert!(vectorcraft_doc::MAX_DEPTH == 32, "TOO_DEEP (and its catalog rows) names the cap");

pub struct ArtboardDeletionGuard {
    pub document: (u64, u64),
    pub artboard: u32,
    pub message: String,
}

/// The maximum retained compatibility renames.
pub(crate) const MAX_SWATCH_RENAMES: usize = 64;
/// The maximum retained identity notifications between frontend drains.
pub(crate) const MAX_SWATCH_NOTIFICATIONS: usize = 4096;

pub(crate) enum BatchStepGroups {
    /// `history_move` is the document whose undo group the step moved through older steps in
    /// ([`UndoGroup::history_moves`]).
    Command {
        documents: Vec<u64>,
        switched: Option<usize>,
        history_move: Option<u64>,
    },
    Selection(Option<u64>),
}

/// The values one action batch pass keeps for replay ([`Session::batch_input_notes`]).
pub(crate) struct BatchInputNotes {
    /// The batch depth whose steps are kept. Nested shape trails run deeper and keep their notes.
    pub(crate) depth: u32,
    /// What each step resolved beyond its requested params, in step order (null when nothing).
    pub(crate) notes: Vec<Value>,
    /// The estimated bytes the batch's kept values may still take; `None` once they exceeded it.
    pub(crate) remaining: Option<usize>,
}

pub struct Session {
    docs: Vec<DocState>,
    active: Option<usize>,
    preview_count: u64,
    pub prefs: Prefs,
    /// The units the current workspace uses in place of Preferences ▸ Units ([`Session::unit`]);
    /// the UI sets them when a workspace becomes current. Never saved with the preferences.
    pub unit_overrides: units::UnitOverrides,
    /// The Keyboard Increment the current workspace uses in place of Preferences ▸ General, in
    /// points ([`Session::keyboard_increment`]), set and kept as [`Session::unit_overrides`] is.
    pub keyboard_increment_override: Option<f64>,
    /// Whether Caps Lock is on, as the desktop host reports it; never saved with the preferences.
    pub caps_lock: bool,
    /// Whether a `view.capsLock` call has set [`Session::caps_lock`]. The desktop app keeps a state set before its
    /// first reading of the host's Caps Lock, and takes the host's state at that reading when none was set.
    pub caps_lock_set: bool,
    /// Whether the window that shows this session can invert the colors under selected text
    /// ([`Prefs::invert_text_selection`]), as the UI reports it; false without a window.
    pub can_invert_text_selection: bool,
    pub artboard_deletion_guard: Option<ArtboardDeletionGuard>,
    /// Fill/stroke for new art (the toolbar proxy).
    pub paint: PaintDefaults,
    /// Which proxy is in front (true = Fill, false = Stroke) — the X key toggles.
    pub fill_active: bool,
    /// Internal clipboard: the copied objects and the document resources they use.
    pub clipboard: Clipboard,
    /// The geometry that Copy Repeater Geometry copied last, for Paste Repeater Geometry.
    pub(crate) repeater_geometry_clipboard: Option<Box<vectorcraft_doc::repeater::RepeaterGrid>>,
    /// The Repeater made, changed or released last, whose settings a new Repeater starts from
    /// with [`Prefs::repeater_last_settings`] on; not saved.
    pub(crate) repeater_last: Option<cmd::repeater::last::LastRepeater>,
    /// How many times Copy or Cut has put art, guides or artboards on [`Self::clipboard`].
    pub(crate) copies: u64,
    /// [`Self::clipboard`] holds what the last Copy or Cut put there, not what an import put there.
    pub(crate) clipboard_copied: bool,
    /// The host's system clipboard carries enhanced metafiles (Windows): Copy offers other apps an
    /// EMF of the copied objects and, for simple paths, the Windows legacy vector format.
    /// Off by default.
    pub clipboard_metafile: bool,
    /// The paper a first print starts on when none was kept ([`Session::use_print_region`]); not saved.
    pub(crate) region_paper: vectorcraft_pdf::Media,
    /// Executed commands (for actions and debugging), the most recent ones kept ([`Journal`]).
    pub journal: Journal,
    /// About the most memory the undo steps of all the open documents may keep together
    /// ([`History::bytes`]): past it the oldest steps of any of them go, but each keeps its last
    /// [`History::MIN_STEPS`] undo (and redo) steps. [`default_history_budget`] by default.
    pub history_budget: usize,
    /// The budget and histories [`Session::trim_histories`] last left, so it does not count the
    /// steps again while none of them changed.
    pub(crate) histories_seen: Option<history::HistoriesSeen>,
    pub(crate) tool: Box<dyn Tool>,
    /// While Cmd lends `tool` (a selection tool) for a drag: the tool it was lent to, which comes
    /// back as it was at the release ([`Session::pointer`]).
    pub(crate) lender: Option<Box<dyn Tool>>,
    /// The lender available to preview cancellation while the borrowed tool deactivates.
    pub(crate) returning_lender: Option<Box<dyn Tool>>,
    /// While tool actions that end by switching back to a tool that paints with the chosen colors
    /// are applied (the Eyedropper's sample into a stop of the Live Paint Bucket's gradient), and
    /// while a tool such a tool lent is deactivated as it goes back, that tool's id: their paint
    /// commands change the colors it paints with ([`Session::tool_paints`]).
    pub(crate) back_to_painter: Option<&'static str>,
    /// Whose gradient the stop was on when the Eyedropper was last armed to sample into one
    /// (`tool.setOption {stop}`), when it was the gradient a tool paints with
    /// ([`Session::painting_tool`]); None for a stop of the selection's paint. A pick armed for
    /// such a stop samples only into a stop selected on that gradient, and otherwise ends.
    pub(crate) stop_pick: Option<cmd::gradient::StopOwner>,
    /// The point and document revision the Eyedropper was armed for.
    freeform_point_pick: Option<tooling::FreeformPointPick>,
    /// Pointer and key input that came while the tool computed an edit on another thread, each with
    /// its number and view, made in order once the edit is applied.
    held_input: std::collections::VecDeque<(u64, tooling::HeldInput, ViewInfo)>,
    /// Where the pointer went with the button up after the held input, whose replay moves the hover.
    held_hover: Option<tooling::HeldHover>,
    /// The number the next pointer or key event handed to the session gets.
    input_count: u64,
    /// The number of the event whose handling started the edit the tool is computing.
    edit_started_by: Option<u64>,
    /// Set while the tool's edit and the input held for it are applied: the commands that run then
    /// do not start applying them again.
    settling_tool_edit: bool,
    /// Requests for the UI from making held input where nothing could take them (a command, a tool
    /// switch), which the next [`Session::tool_poll`] returns.
    held_ui: Vec<UiRequest>,
    /// The active document (its uid) and its [`History::step`] when the tool last handled a pointer
    /// event or drew its overlays: when they differ at the next one, the tool is told first
    /// ([`vectorcraft_tools::Tool::history_moved`]). None until the first.
    pub(crate) tool_step: Option<(u64, (u64, u64))>,
    /// How many times Undo or Redo has stepped through a document's history, on their own or as
    /// steps of a batch ([`Session::unrecorded_gesture`]).
    pub(crate) history_steps: u64,
    /// The selection of the active document (its uid) as Cmd lent `tool`: what the lent tool's
    /// gesture found, so that one that leaves it as it was picks nothing.
    pub(crate) selection_at_lend: Option<(u64, vectorcraft_doc::Selection)>,
    /// The selection a lent tool's gesture changed and left as it gave `lender` back, in the
    /// document (its uid) it was made in: while it is still that document's selection, the anchors
    /// in it are ones picked, not the Pen's last anchor, and Copy and Cut take them with the Pen or
    /// Curvature tool back too (#6123).
    pub(crate) lent_selection: Option<(u64, vectorcraft_doc::Selection)>,
    /// The selection tool chosen last (Selection, Direct Selection, Group Selection or Shared
    /// Points): the one Cmd lends the other tools. None until one is chosen.
    pub(crate) last_selection_tool: Option<&'static str>,
    /// Temporary choice for a drawing tool's current Cmd/Ctrl hold.
    pub(crate) lent_selection_override: Option<&'static str>,
    /// Direct Selection, Group Selection or Shared Points, whichever was chosen last: the one Cmd
    /// lends the Selection tool. None until one is chosen.
    pub(crate) last_part_selection_tool: Option<&'static str>,
    /// The selection tool Cmd lent the last press, which also takes the double-click or
    /// triple-click that follows it, with the uid of the document and the id of the tool it was
    /// lent from: a follow-up in another document, after a tool switch (also one back to the same
    /// tool) or after the tool starts afresh is not lent. None when the press was not lent.
    pub(crate) press_lent: Option<(Option<u64>, &'static str, &'static str)>,
    /// The uid of the document in which a Cmd press with the Selection tool armed Select Behind
    /// ([`Session::behind_armed`]): Cmd has been held since. None once Cmd is let go, the tool
    /// changes or another document becomes active.
    pub(crate) behind_armed: Option<Option<u64>>,
    /// The selection tool a Cmd press would borrow at the pointer, as [`Session::hover_tool_at`]
    /// or [`Session::cursor`] last found it with Cmd held (None inside when it found none), with
    /// the document state, active tool and keys it was found for. None when it was last asked
    /// without Cmd.
    pub(crate) hover_lent: Option<(tooling::HoverKey, Option<&'static str>)>,
    pub(crate) borrowed_handle_hover: Option<tooling::BorrowedHandleHover>,
    pub(crate) last_view: ViewInfo,
    /// The document the next press was made on ([`Session::set_press_shown`]).
    press_shown: Option<ShownDocument>,
    /// The points and segments picked on the art the held press was made on ([`Session::put_back_shown_picks`]).
    shown_picks: Option<tooling::ShownPicks>,
    /// The selection tools' measurements for the active document as it is: a pointer move or a
    /// cursor asked for again over an unchanged document and selection measures nothing again.
    pub(crate) preview_memo: vectorcraft_tools::select::PreviewMemo,
    depth: u32,
    /// Suppresses undo step subjects for explicit targets and edits to parts of objects.
    suppress_step_subject: bool,
    /// Set while saved steps play ([`Session::replay`]): [`Session::execute`] then takes keys the
    /// command's params description doesn't name instead of refusing them.
    replaying: bool,
    /// Set while a tool or its dialog draws ([`Session::set_drawn_by_hand`]).
    drawn_by_hand: bool,
    /// Set while the `links.update` runs that a requested look at the linked files ends with
    /// ([`Session::ask_link_update`]), which Action Studio records as `links.updateChanged`.
    updating_changed_links: bool,
    /// Set when a command that draws a shape was journaled outside saved steps
    /// ([`Session::take_shape_drawn`]).
    shape_drawn: bool,
    /// The categories `prefs.reset` reset, `None` for every one ([`Session::take_prefs_resets`]).
    prefs_resets: Vec<Option<&'static str>>,
    /// This session, as the one that sets a preference the whole process shares: a failed batch takes back
    /// only what its own session set ([`cmd::prefscmds::SavedPrefs`]).
    setter: vectorcraft_doc::process_setting::Setter,
    /// The saved export presets deleted since the last [`Session::take_deleted_export_presets`].
    pub(crate) deleted_export_presets: std::collections::BTreeSet<String>,
    /// The last file each open document was saved to as its own ([`Session::take_saved_files`]).
    saved_files: Vec<cmd::fileio::SavedFile>,
    /// Set when the active tool panicked (see [`guard`]); reported by the next tool event.
    tool_panic: Option<EngineError>,
    /// How many times switching or closing documents, or replacing the active one, has started the
    /// tool afresh ([`Session::tool_resets`]).
    tool_resets: u64,
    /// Whether the tool's options were set after it last started afresh
    /// ([`Session::tool_set_since_reset`]).
    tool_set_since_reset: bool,
    /// Draw Normal / Behind / Inside (toolbar drawing modes).
    pub draw_mode: DrawMode,
    /// The path new art is drawn inside (Draw Inside).
    pub draw_inside: Option<NodeId>,
    /// How many times `view.drawMode` picked a drawing mode. A document left in Draw Inside gets
    /// it back when it is current again only while this is unchanged ([`DocState::draw_inside_left`]).
    pub(crate) draw_mode_picks: u64,
    untitled_counter: u32,
    /// Session-level state of the menu commands (saved selections, guide lock).
    pub(crate) menu: cmd::menucmds::MenuState,
    /// The selected gradient stop (`gradient.selectStop`) and whose gradient it was selected on,
    /// shared by the Gradient tool's annotator, the Gradient and Color panels and agents: read it
    /// with [`Session::selected_stop`].
    pub(crate) gradient_stop: Option<(usize, cmd::gradient::StopOwner)>,
    /// Successful `gradient.selectStop` commands on any gradient, including the same index or none.
    pub(crate) gradient_stop_writes: u64,
    /// Live watches for successful gradient stop and midpoint selection commands, keyed by gradient owner.
    pub(crate) gradient_selections: Vec<(StopOwner, std::sync::Weak<std::sync::atomic::AtomicU64>)>,
    /// The Gradient panel's selected midpoint diamond (the one after that stop) and whose gradient it was selected
    /// on: read it with [`Session::selected_gradient_midpoint`].
    pub(crate) gradient_mid: Option<(usize, cmd::gradient::StopOwner)>,
    /// Successful `gradient.selectMidpoint` commands on any gradient, including the same index or none.
    pub(crate) gradient_midpoint_writes: u64,
    /// The Appearance panel's active fill/stroke row (`appearance.setActiveItem`); not saved. Read
    /// it through [`Session::appearance_item`], which drops it once the selection changes.
    pub(crate) active_appearance_item: Option<cmd::appearance::ActiveItem>,
    /// Successful `appearance.setActiveItem` commands outside a preview, including the same row or none.
    pub(crate) appearance_item_writes: u64,
    /// What the Eyedropper picked up last (`appearance.copyFrom`): an Alt-click with nothing
    /// selected puts it on the object clicked (#4382). Not saved.
    pub(crate) eyedropper_sample: Option<cmd::appearance::Sample>,
    /// The last solid colour applied (the toolbar's Color button; `,` applies it again).
    pub last_solid: Color,
    /// The last gradient applied (the toolbar's Gradient button; `.` applies it again).
    pub last_gradient: GradientPaint,
    /// Recently applied solid colours, newest first (the Recent Colors rows), fed by every paint
    /// command whichever frontend runs it.
    pub recent_colors: Vec<Color>,
    /// A paint applied by a live preview: remembered when the interaction commits.
    pub(crate) pending_paint: Option<Paint>,
    /// The last color, the last gradient, the recent colors and the paint that waits for them from before the open undo
    /// groups, and the paints applied since then, each with its group. A canceled group takes back its own ones. Only used
    /// while a group is open.
    pub(crate) paints_outside_groups: Option<cmd::paint::GroupPaints>,
    /// User Defined and loaded swatch libraries (Window → Swatch Libraries); not saved.
    pub swatch_libraries: cmd::swatchlib::Libraries,
    /// The local folder of material packages, set by the desktop app without loading their images.
    pub material_library_dir: Option<String>,
    /// A desktop worker may parse an ambientCG archive before its matching install command.
    #[cfg(not(target_arch = "wasm32"))]
    pub prepared_material_source: Option<cmd::materials::ambientcg::PreparedDownload>,
    /// Where Create Font and `document.installFont` install fonts; `None` until the app sets it.
    #[cfg(not(target_arch = "wasm32"))]
    pub own_fonts: Option<Arc<font_install::OwnFonts>>,
    /// The graph designs of the documents loaded as swatch libraries (Window → Swatch Libraries →
    /// Other Library…), for the Graph Column and Graph Marker dialogs; not saved.
    pub graph_design_libraries: cmd::swatchlib::DesignLibraries,
    /// The selected freeform gradient point (`paint.freeform.selectPoint`) and whose gradient it
    /// was selected on: read it with [`Session::selected_freeform_point`].
    pub(crate) freeform_point: Option<(usize, cmd::gradient::StopOwner)>,
    /// User Defined and loaded graphic style libraries (Window → Graphic Style Libraries); not saved.
    pub style_libraries: cmd::stylelib::Libraries,
    /// User Defined and loaded symbol libraries (Window → Symbol Libraries); not saved.
    pub symbol_libraries: cmd::symbollib::Libraries,
    /// User Defined and loaded brush libraries (Window → Brush Libraries); not saved.
    pub brush_libraries: cmd::brushlib::Libraries,
    /// The custom arrowheads of the arrowheads file (`stroke.arrowheads.*`); none without one.
    pub arrowheads: cmd::arrowheads::Arrowheads,
    /// The custom bevels of the bevels file (`threeD.bevels.*`); none without one.
    pub bevels: cmd::bevels::Bevels,
    /// The id each loaded library outside a request's read roots has been shown under, by its own id
    /// ([`cmd::swatchlib::concealed_library_ids`]), kept for the session.
    shown_library_ids: std::sync::Mutex<std::collections::BTreeMap<String, String>>,
    /// The Libraries panel's libraries of graphics, colours and text styles (`library.*`).
    pub libraries: cmd::library::Libraries,
    /// Where the saved PDF presets are kept, one file each; `None`: only for the session
    /// ([`Session::attach_pdf_preset_store`]).
    pdf_preset_dir: Option<std::path::PathBuf>,
    /// The custom dictionary file Edit › Spelling › Add and Edit Custom Dictionary save to; `None`:
    /// the words are kept only for the process ([`Session::attach_custom_dictionary`]).
    dictionary_file: Option<std::path::PathBuf>,
    /// Where the ICC profiles `color.loadProfile` loads are kept; `None`: only for the process
    /// ([`Session::attach_profile_store`]).
    profile_dir: Option<std::path::PathBuf>,
    /// The file Edit › Color Settings are kept in; `None`: only for the process
    /// ([`Session::attach_color_settings`]).
    color_settings_file: Option<std::path::PathBuf>,
    /// Where the plug-ins `plugin.install` installs are kept; `None`: only for the process
    /// ([`Session::attach_plugin_store`]).
    plugin_dir: Option<std::path::PathBuf>,
    /// Plug-in loads running on worker threads, oldest first ([`Session::poll_plugin_loads`]).
    plugin_loads: std::collections::VecDeque<store::PluginLoad>,
    /// Whether the loads of the stored plug-ins and of the plug-ins folder go on after the call
    /// that starts them ([`Session::load_plugins_in_background`]).
    plugin_loads_in_background: bool,
    /// The Scripts folder, whose scripts File › Scripts lists; `None`: no folder
    /// ([`Session::attach_scripts_dir`]).
    scripts_dir: Option<std::path::PathBuf>,
    /// The Startup Scripts folder, whose scripts `script.startup.run` runs; `None`: no folder
    /// ([`Session::attach_startup_scripts_dir`]).
    startup_scripts_dir: Option<std::path::PathBuf>,
    /// How listings of the Scripts and Startup Scripts folders measure their time
    /// ([`Session::set_script_listing_clock`]).
    script_listing_clock: script::folder::Clock,
    /// The folder of File Info's metadata templates; `None`: no folder
    /// ([`Session::attach_metadata_templates_dir`]).
    metadata_templates_dir: Option<std::path::PathBuf>,
    /// The folder of the New Document profiles `file.new` starts documents from; `None`: none,
    /// every document starts with the defaults ([`Session::attach_new_doc_profiles`]).
    new_doc_profile_dir: Option<std::path::PathBuf>,
    /// The folder of the proof setups `view.proofSetup.save` saves by name and View → Proof Setup
    /// lists; `None`: no folder ([`Session::attach_proof_setups`]).
    proof_setup_dir: Option<std::path::PathBuf>,
    /// How many proof setup files `view.proofSetup.save` wrote ([`Session::proof_setup_saves`]).
    proof_setup_saves: u64,
    /// The folder of each script's data folder (`Folder.userData`), beside which the grants file
    /// keeps the file access people allowed scripts; `None`: no folder
    /// ([`Session::attach_script_data`]).
    script_data_dir: Option<std::path::PathBuf>,
    /// A filter's output that a run made in the background handed in for `plugin.run` to apply
    /// ([`cmd::plugin::FilterRun::hand_in`]); the next `plugin.run` takes it.
    plugin_output: Option<cmd::plugin::HandedIn>,
    /// The files a person picked for the plug-in run that starts next
    /// ([`Session::hand_plugin_files`]); that run spends them, whatever it does.
    plugin_files: Option<cmd::plugin_files::Handed>,
    /// Folders of the app's own data, whose files no plug-in is given
    /// ([`Session::keep_from_plugins`]).
    #[cfg(not(target_arch = "wasm32"))]
    own_dirs: Vec<std::path::PathBuf>,
    /// What each panel plug-in keeps between its events, by plug-in id (`plugin.panelEvent`): the
    /// `state` it last returned, handed back with its next event, with the plug-in's
    /// [`vectorcraft_plugins::registry::removed_at`] when it was given the state it answered: a
    /// removal in any session since ends it. Not saved.
    panel_states: std::collections::BTreeMap<String, (u64, serde_json::Value)>,
    /// The modules a load in another place checked, with the manifest it read
    /// ([`Session::hand_in_checked_plugin`]), the newest last.
    plugin_checked: Vec<cmd::plugin::Checked>,
    /// The run of a filter that calls commands that holds the documents while the web build's
    /// plug-in worker runs it ([`cmd::plugin::FilterRun::begin_calls`]). Boxed, as
    /// `held_interaction` is.
    plugin_calling: Option<Box<cmd::plugin::Calling>>,
    /// What a person approved for the next `plugin.install` ([`Session::approve_plugin_install`]);
    /// that install spends it, whatever it does.
    plugin_install_approval: Option<cmd::plugin::InstallApproval>,
    /// `plugin.install` takes `grant` and `allowHeavy` from any request
    /// ([`Session::allow_plugin_grants_from_requests`]).
    plugin_grants_from_requests: bool,
    /// URLs recently given in the Attributes panel (`attributes.set {url}`), newest first, at most
    /// [`cmd::RECENT_URLS`]; not saved.
    pub recent_urls: Vec<String>,
    /// The saved tracing presets' revision and latest changes ([`Session::trace_presets_revision`]).
    pub(crate) trace_preset_changes: cmd::TracePresetChanges,
    /// The saved PDF and flattener presets' revision ([`Session::export_presets_revision`]).
    export_presets_revision: u64,
    /// How many times another document became the current one ([`Session::activations`]).
    activations: u64,
    /// The language the UI is drawn in (a language code, never `auto`), set by the UI each frame;
    /// `None` without one (headless), where an explicit `interfaceLanguage` preference counts.
    /// Japanese gives new type the Japanese defaults ([`Session::japanese_interface`]).
    pub ui_language: Option<String>,
    /// Parameters the running top-level command resolved from the preferences or the clock, added
    /// to its journal entry so a replay does the same ([`Session::note_journal`]).
    journal_note: serde_json::Map<String, Value>,
    /// The child parameters one action batch pass keeps for replay, at its batch depth.
    pub(crate) batch_input_notes: Option<BatchInputNotes>,
    /// The depth of the command whose values [`Session::note_journal`] keeps: 1 (the top-level
    /// command), or a step's while a batch runs it ([`Session::execute_step`]).
    note_depth: u32,
    /// The running top-level query command changed the selection and is journaled like any other
    /// command ([`Session::journal_query`]).
    journal_query: bool,
    /// The selected appearance when a command chose defaults or kept them during a character edit
    /// (inner None means no selection). Inheritance skips that appearance. After a character edit,
    /// the next successful batch step can inherit again unless it chooses or keeps the defaults
    /// itself ([`Session::inherit_new_art`]).
    pub(crate) defaults_only_ran: Option<Option<cmd::newart::NewArtSource>>,
    /// The stroke weight Undo of a weight step gave back to new art, with the appearance new art takes from the
    /// selection then. Until the next top-level command starts, as for `defaults_only_ran`, the weight stays beside that
    /// appearance ([`Session::inherit_new_art`]).
    pub(crate) weight_given_back: Option<(f64, cmd::newart::NewArtSource)>,
    /// From `edit.undoGroup.begin` to `edit.undoGroup.end`: the name of the undo step (`None`: after
    /// its first edit). Each document opened or created meanwhile opens an undo group of its own
    /// ([`Session::add_document`]). `None` otherwise.
    pub(crate) explicit_undo_group: Option<Option<String>>,
    /// While `command.batch` runs: the documents its steps closed or replaced (Revert) and the
    /// journal before they canceled an undo group, which an error brings back; `None` otherwise.
    pub(crate) batch_stash: Option<interaction::BatchStash>,
    /// The art made by the steps played so far of an action that plays in several batches, for the
    /// next one ([`Session::set_action_art`]).
    pub(crate) action_art: Option<action_art::ActionArt>,
    /// The art that the steps of the last journaled batch made while an action records.
    pub(crate) step_art: Vec<action_art::BatchStepArt>,
    /// The pivot of the last transform with an explicit `origin` or a matrix that has a fixed point,
    /// relative to the bounding box the objects had before it: Action Studio records this as
    /// `originRel` instead of the artboard-space `origin`.
    pub(crate) rotate_pivot_rel: Option<cmd::relative_point::RelativePoint>,
    /// The origins that a command or its steps gave ([`cmd::actionstudio::StepOrigins`]), until
    /// [`Session::preview`] keeps those of a previewed `command.batch` or
    /// [`Session::record_action_studio_after`] records them.
    pub(crate) step_origins: cmd::actionstudio::StepOrigins,
    /// The effects whose replacement a frontend asks about ([`Session::watches_effect`]).
    watched_effects: std::collections::HashSet<EffectSlot>,
    /// The watched effects that the running command, its steps or a preview replaced, until
    /// [`Session::note_replaced_effects`] stops watching them or [`Session::preview`] keeps them in its interaction.
    replaced_effects: Vec<EffectSlot>,
    /// The documents closed last ([`Session::closed_documents`]).
    pub(crate) closed: session::closed::Closed,
    /// Selection commands to replay before a batch step switches documents. Present only
    /// while running that step. The optional document UID identifies the departing undo group.
    pub(crate) batch_step_prefix: Option<Vec<(Option<u64>, journal::JournalEntry)>>,
    /// The running command or tool is restoring a saved selection.
    pub(crate) restoring_selection: bool,
    /// After `command.batch` ran its steps, until the top-level command notes its entry in the undo
    /// groups: for each step, the documents ([`DocState::uid`]) whose undo groups it belongs to, and
    /// the index of the document it left active when it changed the active document.
    pub(crate) batch_steps: Option<Vec<BatchStepGroups>>,
    /// After `command.batch` kept a color-mode step's new-art colors, or a pattern command recorded
    /// the new-art paints it changed, until the top-level command has inherited the selection's
    /// appearance: the documents ([`DocState::uid`]) whose newest history step takes the colors the
    /// command finally left.
    pub(crate) batch_paint_docs: Vec<u64>,
    /// Bounded identity notifications for subscribed frontends and the compatibility rename record.
    /// Contains names and tokens only, without retaining document or collection snapshots.
    pub(crate) swatch_renames: swatch_state::Notifications,
    /// The composite fonts (lowercase names) that the open documents defined when the font
    /// database was last brought in step with them ([`cmd::compositefonts::sync`]).
    pub(crate) composite_names: Vec<String>,
    /// Every composite font (lowercase name) this session has registered in the font database:
    /// type read for opening may have been laid out in one that is gone by the time it opens.
    pub(crate) composite_names_registered: std::collections::HashSet<String>,
    /// While a command that changes nothing in the document runs (a query, or one of
    /// [`command_sets::JOURNALED_READS`]): it reads the instance of an object selected in a symbol
    /// instance's art.
    pub(crate) reading: bool,
    /// While [`Session::place_read`] runs `file.place`: the file read for it, which the command
    /// places instead of reading the file; `None` otherwise.
    pub(crate) place_hand_off: Option<cmd::place::PlaceRead>,
    /// While a script places or relinks a file as an image: `Some(true)`, and `file.place` or
    /// `links.relink` refuses a file that holds no image before the document changes, setting it to
    /// `Some(false)`; `None` otherwise.
    pub(crate) image_only: std::cell::Cell<Option<bool>>,
    /// While a script places a file as a group of vector art: `Some(true)`, and `file.place` refuses
    /// a file before the document changes when it holds an image or text, setting this to
    /// `Some(false)`, or when its first page or artboard shows no art; `None` otherwise.
    pub(crate) vector_only: std::cell::Cell<Option<bool>>,
    /// While [`Session::place_queue_read`] runs `file.place.queue`: the files read for it, which
    /// the command loads the place cursor with instead of reading them; `None` otherwise.
    pub(crate) queue_hand_off: Option<cmd::place::QueueRead>,
    /// The automation roots in force when the place cursor was last loaded (`None`: none were).
    /// The cursor places its files later, on a click that may come from the person at the
    /// keyboard: those files, and the files they link to, are read under these roots, so a queue
    /// an agent loaded never reads beyond what it was given.
    pub(crate) place_queue_roots: Option<std::sync::Arc<file_access::AutomationRoots>>,
    /// How many times the place cursor has been loaded ([`Session::place_queue_loads`]).
    pub(crate) place_queue_loads: u64,
    /// While [`Session::import_image_read`] runs `clipboard.importImage`: the image read for it,
    /// which the command loads instead of reading `dataBase64`; `None` otherwise.
    pub(crate) image_hand_off: Option<cmd::clipboard::ImageRead>,
    /// While [`Session::import_art_read`] runs the command that loads vector art another app
    /// copied: the art read for it, which the command loads instead of reading `dataBase64`;
    /// `None` otherwise.
    pub(crate) art_hand_off: Option<cmd::clipboard::ArtRead>,
    /// The images read and converted for the next `links.embed` ([`Session::hand_in_embed`]).
    pub(crate) embed_hand_off: Option<cmd::links::EmbedRead>,
    /// The files read for the `links.relink` calls that follow ([`Session::hand_in_relink`]).
    pub(crate) relink_hand_off: Option<cmd::links::RelinkRead>,
    /// The files read for the next `links.update` ([`Session::hand_in_update`]).
    pub(crate) update_hand_off: Option<cmd::links::UpdateRead>,
    /// What a [`cmd::TraceRun`] traced, until the next `imageTrace.make` or
    /// `imageTrace.makeAndExpand` takes it ([`cmd::Traced::hand_in`]).
    pub(crate) trace_hand_off: Option<cmd::Traced>,
    /// What a [`cmd::CenterlineRun`] traced, until the next `addon.pathtools.centerline` takes it
    /// ([`cmd::CenterlineFound::hand_in`]).
    pub(crate) centerline_hand_off: Option<std::sync::Arc<cmd::CenterlineFound>>,
    /// The Concept to Vector providers and the jobs made with them ([`cmd::conceptvector`]); not
    /// saved.
    pub(crate) concept: cmd::conceptvector::ConceptState,
    /// The matches a [`cmd::RetypeSearch`] made and the installed fonts it found, until the next
    /// `type.retype`, `type.retypeFonts` or `type.retypeScan` takes them ([`cmd::RetypeFound::hand_in`]).
    pub(crate) retype_hand_off: Option<cmd::RetypeFound>,
    /// Whether a click or drag of the place cursor asks the frontend to place its file
    /// ([`UiRequest::Place`]) instead of running `file.place`: the desktop app sets it to read the
    /// file off the UI thread. False: the file is placed at once.
    pub place_cursor_requests: bool,
    /// While [`Session::prepare_package`] runs `file.package`: the package the command prepared,
    /// which it leaves here instead of writing it; `None` otherwise.
    pub(crate) package_hand_off: Option<Option<cmd::package::Package>>,
    /// Encoded files handed to [`Session::prepare_web_export`] instead of being written.
    pub(crate) web_hand_off: Option<Option<cmd::webexport::WebExportFiles>>,
    /// While [`Session::prepare_screen_export`] runs `document.exportForScreens` or
    /// `assets.export`: the export the command prepared, which it leaves here instead of writing
    /// it; `None` otherwise.
    pub(crate) screens_hand_off: Option<Option<cmd::fileio::ScreenExport>>,
    /// While [`Session::prepare_mesh_export`] runs `assets.export3D`: the export the command
    /// prepared, which it leaves here instead of making its files; `None` otherwise.
    pub(crate) mesh_hand_off: Option<Option<cmd::MeshExport>>,
    /// While [`Session::prepare_print`] runs `file.print`: the job the command prepared, which it
    /// leaves here instead of composing it; `None` otherwise.
    pub(crate) print_hand_off: Option<Option<cmd::print::PrintTask>>,
    /// The check the app makes of the files an export it runs is about to write: when it holds for
    /// any planned output before writing, `document.exportForWeb`, `document.exportForScreens`, `assets.export` and
    /// `assets.export3D` write nothing and reply `{replaces: [path…]}` with those, for the app to
    /// ask about. A collision during commit can follow already completed files.
    /// A preset folder outside the read roots uses relative names in its reply.
    /// The app sets it for the one command; `None` otherwise, and the files are
    /// replaced.
    pub replace_check: Option<cmd::fileio::ReplaceCheck>,
    /// Where Data Recovery keeps its copies ([`cmd::recovery`]).
    pub recovery: cmd::recovery::Recovery,
    /// The running script's job, while there is one: the mutation lease ([`script`]).
    pub(crate) script_key: Option<script::JobKey>,
    /// The text the person had selected when the running script started ([`script::user_text`]).
    pub(crate) script_user_text: Option<script::user_text::UserText>,
    /// The tool's options as the run that ended last left text in edit, until the person types,
    /// presses a key, copies or clicks ([`Session::script_left_text`]).
    pub(crate) script_text_left: Option<Value>,
    /// The named script engines this session keeps ([`script`]).
    pub(crate) script_engines: script::EnginesKey,
    /// Stops the running script at its next instruction; the same flag for every run.
    pub(crate) script_stop: vectorcraft_js::Interrupt,
    /// The report of the run that ended last.
    pub(crate) script_report: Option<Value>,
    /// The Script Console's lines ([`script::console`]).
    pub(crate) script_console: script::console::Console,
    /// The runs started in this session, which numbers each run's console lines.
    pub(crate) script_runs: u64,
    /// `script.run` starts the job and returns, and the frontend advances it once per frame
    /// ([`Session::script_pump`]). Off, `script.run` advances it to its end.
    pub script_frames: bool,
    /// The runs `script.startup.run` queued in the app, each started when the run before it ends
    /// ([`Session::script_pump`]).
    pub(crate) script_queue: std::collections::VecDeque<script::startup::Queued>,
    /// The file access scope of the request that queued [`Self::script_queue`], in which each queued
    /// run starts and is read.
    pub(crate) script_queue_scope: Option<file_access::ScopeHandle>,
    pub(crate) script_queue_then: Option<script::Request>,
    /// While a startup script runs: the launch marker's entry naming it
    /// ([`vectorcraft_plugins::safe_mode::loading`]).
    pub(crate) startup_loading: Option<vectorcraft_plugins::safe_mode::Loading>,
    /// The queued runs that could not start, as (name, error), until the frontend takes them
    /// ([`Session::take_startup_failures`]).
    pub(crate) startup_failures: Vec<(String, String)>,
    /// Each open document's highest next id a run has seen, by [`DocState::uid`].
    pub(crate) script_high_water: std::collections::HashMap<u64, u64>,
    /// The styles the steps of a batch a script runs removed or renamed and the documents they
    /// reverted ([`script::note_style_lists`]).
    pub(crate) script_style_trail: script::StyleTrail,
    /// While a slice of a script runs in this session.
    pub(crate) script_in_run: bool,
    /// The ScriptUI palettes the named engines' runs showed, and the events that wait for a run
    /// ([`script::palettes`]).
    pub(crate) script_palettes: script::palettes::Palettes,
    /// A script's `file.new` asked for Overprint Preview, which is turned on when the run ends and
    /// is not turned on when the run fails.
    pub(crate) overprint_after_run: bool,
    /// The one command a member of the script object model runs past
    /// [`script::refused_to_scripts`] while it is set: `file.print` for `Document.print`, after the
    /// member checked its options and its file.
    pub(crate) script_unfenced: Option<&'static str>,
    /// The offset of local time from UTC that the next run's `Date` and `XMPDateTime` use:
    /// [`script::local_time::system`], the computer's time zone, unless it is changed.
    pub script_local_offset: script::local_time::LocalOffset,
    /// The printers the frontend lists for the next run, which takes them: `app.printerList` and
    /// `Document.print` to a printer read them. `None`: scripts cannot print to a printer here.
    pub script_printers: Option<script::printing::Printers>,
    /// The jobs the last run that printed to a printer prepared, until the frontend takes them
    /// ([`Session::take_script_prints`]).
    pub(crate) script_prints: Vec<script::printing::PreparedPrint>,
    /// The copy of the frontend's workspaces the next run takes: `app.saveWorkspace` and the other
    /// workspace methods change it. `None`: there are no workspaces here.
    pub script_workspaces: Option<Box<dyn script::workspaces::ScriptWorkspaces>>,
    /// The changes the kept runs made to the workspaces, until the frontend takes them
    /// ([`Session::take_script_workspace_changes`]).
    pub(crate) script_workspace_changes: Vec<script::workspaces::WorkspaceChange>,
    /// The files that the frontend's running saves make documents' own once they are written, each with its document's uid:
    /// a save of another document does not take them ([`cmd::fileio::check_not_open_elsewhere`]). Empty without
    /// background saves.
    pub saving_files: Vec<(u64, String)>,
    /// The desktop app supplies each window by (document uid, runtime window identity) while a
    /// script runs. Scripts read them as `Document.views`, and the app applies their zoom, center,
    /// and screen mode. This list is empty without windows (headless).
    /// View state: not saved, not undoable, and a run that fails keeps what it changed.
    pub window_views: Vec<((u64, u64), WindowView)>,
    /// Write recovery copies of the unsaved documents before a run, and don't start without them.
    pub script_copy_first: bool,
    /// While the active tool's actions run: their commands aren't "a command from outside the
    /// tool" ([`Session::after_command`]).
    pub(crate) in_tool_actions: bool,
    /// A Deselect notification to deliver after the active tool's actions finish.
    pub(crate) pending_deselection: bool,
    /// The events plug-ins react to that wait for delivery, and how the documents were at the last
    /// check ([`plugin_events`]).
    pub(crate) plugin_events: plugin_events::PluginEvents,
    /// The frontend delivers plug-in events by the frame ([`Session::deliver_plugin_events`]). Off,
    /// each top-level command delivers them when it ends. When on, the frontend calls
    /// [`Session::begin_plugin_event_frame`] once before each frame's deliveries.
    pub plugin_event_frames: bool,
    /// The warnings of the previews that settling an interaction applied, while a top-level command
    /// or the tool's actions collect them ([`Session::collect_settled_warnings`]).
    settled_warnings: Option<Vec<String>>,
    /// The interaction a command from outside the tool set aside while it runs
    /// ([`Session::outside_interaction`]). Boxed: it is large, and a session can lie on the stack.
    held_interaction: Option<Box<HeldInteraction>>,
    /// While [`Session::preview`] runs its command: its edits are the interaction's own.
    previewing: bool,
    /// While [`Session::check_before_edit`] runs a command: its first edit stops it.
    checking_before_edit: bool,
    /// While [`cmd::oncanvas::holding`] runs a command: the turned blend keys its edit keeps in the
    /// placement they are drawn in.
    held_keys: Option<vectorcraft_doc::hit::HeldKeys>,
    /// The images Remove Background decoded during the interaction's preview steps, emptied when
    /// it ends ([`cmd::DecodedImages`]).
    pub(crate) decoded_images: cmd::DecodedImages,
    /// Envelope Options with no envelope selected: the options and fidelity new envelopes get
    /// (`None`: the reference app's defaults, fidelity 50); not saved.
    pub(crate) envelope_defaults: Option<(vectorcraft_doc::live::EnvelopeOptions, f64)>,
    /// The Liquify stroke the last live preview applied, which the next sample of the drag goes on
    /// from ([`cmd::distortcmds::LiquifyStroke`]).
    pub(crate) liquify_stroke: Option<Box<cmd::distortcmds::LiquifyStroke>>,
    /// A press on the Plane Switching Widget is under way: its drag and release are the widget's.
    pub(crate) plane_widget_press: bool,
    /// The pointer button is held: the last pointer event was a press or a drag, not a release or
    /// a move ([`Session::pointer_held`]).
    pub(crate) pointer_held: bool,
    /// The active tool, or the tool it lends for the press, took the press the pointer holds. A tool
    /// chosen or started afresh since the press took none ([`Session::tool_holds_press`]).
    pub(crate) tool_pressed: bool,
    /// While [`Session::pointer_samples`] feeds a pass's samples to the tool, the tool's previews are
    /// held in [`Self::sampled_preview`] instead of being applied.
    pub(crate) holds_previews: bool,
    /// The last preview the tool asked for during [`Session::pointer_samples`], not yet applied. It is
    /// applied before any other action of the tool, before a preview of another command, and when the
    /// samples end.
    pub(crate) sampled_preview: Option<(String, serde_json::Value)>,
    /// [`Session::pointer_samples`] is feeding a batch of samples to the tool: what their previews drew is
    /// on show only once the batch ends ([`Interaction::copy_shown`]).
    pub(crate) feeds_samples: bool,
    /// The [`crate::Interaction::id`] the tool's last `Action::Begin` began or joined, until the tool commits or
    /// cancels it. It stays set when something else ends the interaction, so the rest of the gesture does not act on
    /// an interaction opened since ([`Session::tool_drag_ended`]).
    pub(crate) tool_drag: Option<u64>,
    /// The tool closed its drag while the press goes on, so a drag the same press starts over does not
    /// join an interaction opened since. Also set when the drag ends in a caller's interaction it joined, which
    /// stays open ([`Session::leave_joined_interaction`]). Cleared when that drag opens its own interaction and when
    /// the press ends.
    pub(crate) ended_gesture: bool,
    /// The documents the press under way found, while it names points or segments by number and has not begun its drag
    /// ([`Session::drop_renumbered_press`]).
    pub(crate) pressed_art_in: Option<tooling::PressDocuments>,
    /// The press under way, from its press to its release, also after a move that shows the button
    /// was let go elsewhere ([`Self::pointer_held`] is false from there on).
    pub(crate) press_drag: Option<tooling::PressDrag>,
    /// The id and persistent options of the tool when the press under way began, which a dropped
    /// press puts back ([`Session::drop_tool_press`]).
    pub(crate) press_options: Option<(String, serde_json::Map<String, serde_json::Value>)>,
    /// An option of the active tool was set during the press under way, which stored all of its
    /// options, so a dropped press stores the options it puts back.
    pub(crate) press_options_stored: bool,
    /// The engine saves the selection and active layer before a Type press and restores them if it drops.
    pub(crate) press_type_selection: Option<(Selection, Option<NodeId>)>,
    /// The freeform gradient point selected once the tool took the press under way, which a
    /// dropped press selects again, with changes made by outside commands during the press
    /// ([`Session::drop_tool_press`]).
    pub(crate) press_point: Option<Option<(usize, cmd::gradient::StopOwner)>>,
    /// The last press took a dialog's live preview off the document
    /// ([`Session::leave_dialog_preview`]). The marker lasts through release and a pending edit,
    /// so an interaction the gesture begins, typing at the caret it placed included, is marked
    /// [`crate::Interaction::over_dialog_preview`]. Choosing another tool clears it.
    pub(crate) press_left_dialog_preview: bool,
    /// A guide being dragged out of a ruler ([`Session::ruler_guide`]).
    pub(crate) ruler_guide: Option<vectorcraft_tools::rulerguide::NewGuide>,
    /// The rulers' origin being dragged out of their corner ([`Session::ruler_origin_drag`]).
    pub(crate) ruler_origin: Option<vectorcraft_tools::rulerguide::OriginDrag>,
    /// Which selected type overflows its frame, for the ports every tool but the Type tools shows.
    pub(crate) port_marks: vectorcraft_tools::text::PortMarks,
    /// The last search for the files of missing fonts (`text.findFontFiles`), until another
    /// starts; dropping it stops it.
    pub(crate) font_search: Option<cmd::fontfiles::FontSearch>,
    /// Open documents whose Type selection ended during font reflow before a caller could report it.
    font_reflow_selection_lost: std::collections::HashSet<u64>,
    /// Open documents whose area type kept the wrap shapes it had when their type was measured, each
    /// with its warning ([`Session::take_type_wrap_warning`]). A Revert that replaces the document leaves
    /// its warning behind.
    type_wrap_warnings: std::collections::HashMap<action_art::DocumentKey, &'static str>,
    /// The last search for the files of linked images and placed documents (`links.findFiles`),
    /// until another starts; dropping it stops it.
    pub(crate) link_search: Option<cmd::linkfiles::LinkSearch>,
    /// Where folder searches may go; `None`: this computer's rules ([`cmd::findfiles::Rules`]).
    /// Tests set it.
    pub search_rules: Option<cmd::findfiles::Rules>,
    /// Canvas feedback cached for the pending deferred preview ([`Session::overlays`],
    /// [`Session::deferred_transform_box`]); cleared when the preview params change or the
    /// interaction ends.
    pub(crate) deferred_overlay_cache: Option<tooling::DeferredFeedback>,
    /// The outlines of the art as it was before the drag in progress, kept between frames
    /// ([`Session::overlays`]).
    pub(crate) original_outlines: Option<tooling::OriginalOutlines>,
    /// The walker threads a folder search starts; `None`: [`cmd::findfiles::threads`]. Tests set
    /// it.
    pub search_threads: Option<usize>,
    /// Each open document's linked files' size and modification time when last seen (linked
    /// files changing while the document is open, [`link_watch`]).
    pub link_stamps: std::collections::HashMap<(u64, cmd::links::WatchedPlace), link_watch::Seen>,
    /// For each document whose changed linked files were given out to be read ([`Session::read_changed_links`]),
    /// the objects that a command updated or relinked since.
    pub(crate) newer_link_updates: std::collections::HashMap<u64, std::collections::BTreeSet<u64>>,
    /// The stamps being taken on a worker thread ([`Session::start_link_scan`]).
    pub link_scan: Option<link_watch::LinkScan>,
    /// The contents of linked files being compared with their links on a look's worker thread.
    pub(crate) link_comparison: Option<link_watch::LinkComparison>,
    /// The documents whose changed linked files the next look reads again whatever Update Links says
    /// ([`Session::ask_link_update`]).
    pub(crate) link_update_asked: std::collections::BTreeSet<u64>,
    /// Result of the last desktop DCS plate content check.
    pub(crate) plate_scan: Option<link_watch::PlateScan>,
    /// Whether a desktop view of the links was shown since the last look, so that the next look compares
    /// the contents of linked files and plate files with their links. It stays set until a look starts a
    /// comparison, which none does while an earlier comparison runs.
    pub(crate) link_checks_requested: bool,
    /// Recovered print artwork retained between desktop Preflight panel refreshes.
    pub(crate) preflight_print_art: cmd::print::PreviewArtCache,
    /// The Global Edit Options Start Global Edit matches with (`select.globalEditOptions`); not
    /// saved.
    pub global_edit_options: cmd::globaledit::Options,
    /// The attribute Select Similar Objects selects by (`select.similar`), one of
    /// [`cmd::SIMILAR`]; not saved.
    pub select_similar: &'static str,
    /// Set while [`Session::tool_typed_text`] passes keyboard input to the active tool
    /// ([`vectorcraft_tools::ToolContext::typed_from_keyboard`]).
    keyboard_text: bool,
    /// The messages `app.toast` and [`Session::toast`] queued for the app to show; not saved.
    pub(crate) toasts: cmd::toast::Queue,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

/// Held by the tests that add fonts to the shared [`vectorcraft_text::FontDb::global`] for as long
/// as they run: adding a font clears the database's caches, which would change how another such
/// test's type resolves between its layout and its export.
#[cfg(test)]
pub(crate) fn adding_fonts() -> std::sync::MutexGuard<'static, ()> {
    static FONTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    FONTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the tests that run every command with `{}` run command `id`. `plugin.clearCache` is
/// left out: without an id it empties the cache of every plug-in installed in the process, which
/// includes the caches that the plug-in storage tests check while they run.
/// `tests/plugin_clear_cache.rs` runs it with `{}` in a test binary of its own. So is
/// `text.rescanFonts`: a document of any session in the process gets a new revision when its type is
/// next measured after it, and the tests that run beside it compare revisions. Tests of its own run
/// it with `{}`, each in a process of its own.
#[cfg(test)]
pub(crate) fn runs_with_empty_params(id: &str) -> bool {
    !["plugin.clearCache", "text.rescanFonts"].contains(&id)
}

#[cfg(test)]
use tests::{
    adjust as tests_adjust, colormgmt as tests_colormgmt, large_edits as tests_large_edits, links as tests_links, linkspanel as tests_linkspanel,
    outlinestroke as tests_outlinestroke, persp_select as tests_persp_select, typeclip as tests_typeclip,
};

mod command_sets;
mod doc_state;
mod history;
mod interaction;
mod prefs;
mod sanity;
pub mod script;
mod session;

#[cfg(test)]
pub(crate) use command_sets::SELECTS_GIVEN_IDS;
#[cfg(test)]
use command_sets::given_ids;
pub use command_sets::{
    DRAWS_NEW_ART, DRAWS_SHAPE, FIT_ACTIVE_ARTBOARD, ON_ACTIVE_ARTBOARD, find_selects, journaled_file_query, only_finds, refreshes_fonts,
    waits_for_fonts, waits_for_plugin_loads, waits_for_tool_edit, writes_artwork,
};
pub use doc_state::{
    ContentStamp, DocState, LastSelectionCommand, LayersReveal, Moved, OpenRows, RecalledSelection, SourceFile, SourceStamp, WindowView,
};
#[cfg(test)]
use history::history_budget_for;
pub use history::{
    BOOKMARK_THUMBNAIL_BYTES, BOOKMARK_THUMBNAIL_SIDE, Bookmark, History, HistoryEntry, NamedStep, SUBJECT_NAME_CHARS, StepSubject,
    default_history_budget,
};
pub use interaction::{ArtboardsAgain, Interaction, LastTransform, UndoGroup, UndoScope};
pub(crate) use interaction::{HeldInteraction, PreviewCopies};
pub use prefs::{
    CONVERT_TO_ARTBOARDS_OFFSET_RANGE, ConfinedFolder, DrawMode, KEY_HOLD_DELAY, KEY_HOLD_DELAY_RANGE, PluginBudget, Prefs, ScriptPreference,
    UnreadPreference,
};
pub use sanity::TOO_DEEP;
pub(crate) use sanity::{deselect_hidden, is_guide_path};
pub use session::closed::{ClosedDocument, ClosingAll, MAX_CLOSED};
pub use session::effect_watch::{EffectSlot, effect_at};
pub(crate) use vectorcraft_doc::canvas::coord_limit;
pub use vectorcraft_engine_base::{CHANGED_ON_DISK, EngineError, READ_ONLY_LOCATION, Result, SCRIPT_BUSY, guard, session_files, shell};
#[cfg(test)]
mod tests;
