use std::collections::{HashMap, HashSet};

use vectorcraft_doc::{DocSetup, GridSize, setup::GRID_COLOR_PRESETS};
use vectorcraft_tools::distort::perspective::define::folded_name;
use vectorcraft_tools::rotation_step;

use super::{Color, EyedropperOptions, PathfinderOptions, Value, cmd};
use crate::cmd::unique_name_from;

/// Where new art goes (Illustrator's drawing modes, Shift+D cycles).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrawMode {
    #[default]
    Normal,
    Behind,
    Inside,
}

/// Plug-ins & Scratch Disks › Plug-in Instruction Budget: the instructions an object filter's run
/// may use ([`vectorcraft_plugins::Plugin::large_limits`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginBudget {
    /// The plug-in's own limits.
    #[default]
    Normal,
    /// At least [`vectorcraft_plugins::LARGE_FUEL`] instructions besides those for each byte of
    /// input; the time budget is unchanged.
    Large,
}

/// A saved Default Language as its tag: older preferences hold the language's name, and one the list
/// no longer has reads as the default.
fn language_tag<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    let saved = <String as serde::Deserialize>::deserialize(d)?;
    let tag = vectorcraft_doc::setup::char_language(&saved).ok().flatten();
    Ok(tag.or_else(|| vectorcraft_doc::setup::LANGUAGES.first().map(|(_, t, _)| *t)).unwrap_or_default().to_string())
}

/// Takes the spaces off both ends of `names`, the names of saved presets: the preset commands look a
/// name up without them. Such a name gets a number when another preset has it already, in any case.
pub(crate) fn trim_preset_names<'a>(names: impl Iterator<Item = &'a mut String>) {
    let names: Vec<&mut String> = names.collect();
    let mut taken: HashSet<String> = names.iter().map(|name| name.as_str()).filter(|name| name.trim() == *name).map(folded_name).collect();
    let mut next = HashMap::new();
    for name in names {
        let trimmed = name.trim();
        if trimmed == name.as_str() {
            continue;
        }
        // A name of spaces only stays empty, which is no name.
        *name = unique_name_from(trimmed, &mut next, folded_name, |n| !n.is_empty() && taken.contains(&folded_name(n)));
        taken.insert(folded_name(name));
    }
}

/// The saved presets of a library, with their names trimmed ([`trim_preset_names`]).
fn named_presets<'de, D, T>(saved: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let mut presets = <Vec<Value> as serde::Deserialize>::deserialize(saved)?;
    trim_preset_names(presets.iter_mut().filter_map(|preset| match preset.get_mut("name") {
        Some(Value::String(name)) => Some(name),
        _ => None,
    }));
    presets.into_iter().map(|preset| serde_json::from_value(preset).map_err(serde::de::Error::custom)).collect()
}

/// Application preferences (Edit → Preferences). Fields exposed through `prefs.get` and
/// `prefs.set {key, value}` use camelCase keys validated against [`cmd::prefscmds::PREF_SPECS`].
/// Deserializing `Prefs` fails on a single value of the wrong type: [`Prefs::from_saved`] reads saved
/// preferences.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Prefs {
    // General
    /// Arrow-key nudge distance (General → Keyboard Increment), points.
    pub keyboard_increment: f64,
    pub constrain_angle: f64,
    pub corner_radius: f64,
    pub disable_auto_add_delete: bool,
    /// General › Interpolate Control Points When Moving Anchors: the default of the `interpolate`
    /// param of the commands that move direct-selected anchors (a Direct Selection drag, the arrow
    /// keys, Move, Transform Again). On, the handles of each segment with one moved end are
    /// re-mapped by the turn, scale and move that take its old ends to its new ends. Off (the
    /// default), the handles of a moved anchor move with it and the other handles stay.
    pub interpolate_control_points: bool,
    /// General › Delete Removes Anchor Points and Keeps Paths Joined: the default of the
    /// `keepJoined` param of `edit.clear` (the Delete and Backspace keys and Edit › Clear). On,
    /// Clear removes the direct-selected anchors of a path as Remove Anchor Points does, refitting
    /// the curve around each one, instead of deleting them with their segments. Off (the default),
    /// Clear opens the path there.
    pub delete_keeps_paths_joined: bool,
    /// General › Double-Click Adds Anchor Points: on, a plain double-click on a path segment with
    /// Direct Selection adds an anchor there. Off (the default), the double-click adds nothing.
    pub double_click_adds_anchor_points: bool,
    /// Arc Segment Tool Options › Ease Arc Ends Toward the Chord: the default of the `easeEnds` param of
    /// `shape.arc` (the Arc tool's drag and its dialog). On, an open arc with a slope between 0 and
    /// 100 (either sign) is its quarter-ellipse arc blended with the straight chord between its ends,
    /// in proportion to how far the slope is from 100, so each end leaves partly along the chord.
    /// Off (the default), each end leaves along its base axis.
    pub ease_arc_ends: bool,
    /// Ellipse Tool Options › Keep Ellipses with Other Anchor Counts Live: the default of the `live` param of
    /// `shape.ellipse` (the Ellipse tool's drag and its dialog) for an anchor count other than 4.
    /// On, such an ellipse is live, with its pie angles and pie widgets. Off (the default), it is a
    /// plain path.
    pub keep_ellipse_anchors_live: bool,
    /// Paintbrush Tool Options › Paintbrush Click Draws a Dot: on, a click with the Paintbrush that does not drag,
    /// with no named brush, draws a dot at the click with the current stroke. Off (the default),
    /// the click draws nothing.
    pub paintbrush_click_draws_dot: bool,
    /// General › Repeat › Open Repeat Options After Making a Repeat (off by default).
    /// Radial, Grid and Mirror open Repeat Options after making a repeat. Cancel can undo
    /// a standalone make only while it is still the document's last edit.
    pub repeat_options_on_make: bool,
    /// General › Repeat › Start New Repeaters From the Last Settings (off by default).
    /// With this on, `object.repeater.make` starts from the last Repeater made, changed or
    /// released in the session. Given `data` always takes precedence. Without `data`, saved
    /// steps and calls from a running filter plug-in use defaults. Other calls use defaults
    /// with this off. Call options apply over any starting settings.
    pub repeater_last_settings: bool,
    /// Resize Repeater Grids by Changing the Copy Count (off by default): what new Repeaters start with as their own
    /// Resize Changes Copy Count option in the Repeater panel
    /// ([`vectorcraft_doc::repeater::RepeaterGrid::resize_changes_count`]). The panel sets it while no Repeater is
    /// selected. A Repeater saved before that option existed follows it until a stretch by it, or a change of the
    /// Repeater's options or geometry, gives the Repeater an option of its own. On, stretching a
    /// Repeater with Grid geometry and no template (with its bounding box, turned or not, the Scale tool or the
    /// Transform panel's W and H) resizes only its boundary: the cells keep their size and spacing, so more or fewer
    /// copies fit, and Fixed Tile Count fits the steps to the new boundary
    /// ([`vectorcraft_doc::Scaling::repeater_extent`]). Off, the whole Repeater scales, copies included.
    pub repeater_resize_changes_count: bool,
    /// The Repeater panel menu's Create Mode: what `object.repeater.make` fills when the call names no `boundary` and
    /// no `createMode`. `largest` (the default) fills the path, compound path, type or image with the largest bounds,
    /// `first` the object selected first, and `all` repeats every object without a boundary shape. Saved steps
    /// and calls from a running filter plug-in do not read it.
    pub repeater_create_mode: String,
    pub use_precise_cursors: bool,
    pub show_tool_tips: bool,
    /// General › Show Tool Cards: with tool tips on, a tool button's tool tip is a card with what the
    /// tool does and its keys, for tools that have a description.
    pub show_tool_cards: bool,
    /// Help › Search Commands… also finds the settings inside panels, dialogs and Preferences pages.
    pub search_finds_settings: bool,
    /// Other Script… warns before it runs a chosen script.
    pub show_external_script_warning: bool,
    /// General › Run Startup Scripts: the `.jsx` files of the Startup Scripts folder run when the
    /// app starts and before each script chosen from File › Scripts (`script.startup.run`). Off by
    /// default.
    pub run_startup_scripts: bool,
    pub anti_aliased_artwork: bool,
    /// General › Gradients › Show Contour Gradient Type: the Gradient and Properties panels offer
    /// the Contour type. Off, they show it only for a paint that is a contour gradient. Commands
    /// take contour gradients either way.
    pub show_contour_gradient: bool,
    pub select_same_tint_percent: bool,
    pub show_home_screen: bool,
    /// Action Studio panel menu › Record on Start (off by default): newly opened or created
    /// documents begin with Action Studio recording active instead of paused.
    pub action_studio_auto_record: bool,
    /// General › New Document › Offer a Clipboard Preset Sized to Copied Art (off by default): New
    /// Document lists a Clipboard card the size of the art on the internal clipboard, opens on it,
    /// and marks the cards smaller than that art. The clipboard is read when the dialog opens.
    pub new_document_clipboard_preset: bool,
    pub use_preview_bounds: bool,
    /// The Control bar's Transform Each switch (`object.transformEachByKey`, off by default): with a
    /// key object set, a drag of the bounding box or with a transform tool transforms each selected
    /// object about its own center. The switch is its control: the Preferences window has no row for it.
    pub transform_key_object_each: bool,
    /// Align and Distribute use enclosed outlines and glyph ink for object centers.
    pub align_optical_centers: bool,
    /// The Align panel, the Control bar and the Properties panel show the outside-edge align
    /// buttons (`object.align` with `outsideLeft`, `outsideRight`, `outsideTop` and `outsideBottom`).
    pub align_outside_edges: bool,
    /// The Align panel shows the Push Together buttons (`object.pushTogether`), which send the
    /// Distribute Spacing value.
    pub align_push_together: bool,
    /// Align panel menu › Align to Glyph Bounds › Point Text: Align and Distribute measure point
    /// type by the ink of its glyphs instead of its em box.
    pub align_glyph_bounds_point: bool,
    /// Align panel menu › Align to Glyph Bounds › Area Text: the same for area type, instead of
    /// its frame.
    pub align_glyph_bounds_area: bool,
    /// Preferences › Type › Glyph Bounds › Measure Type by Glyph Bounds (also in the Transform
    /// panel menu): the bounding box, the Transform panel's, Control bar's and Properties panel's X,
    /// Y, W and H, and `object.setBounds` measure each point type object selected as an object (not
    /// inside a selected group) by the ink of its glyphs instead of its em box
    /// ([`crate::Session::bounds_measure`]).
    pub type_glyph_bounds: bool,
    /// Artboard Options › Fade Region Outside Artboard: while the Artboard tool is active, the
    /// canvas draws everything outside the artboards darker, the pasteboard and the art on it.
    pub fade_region_outside_artboard: bool,
    /// Artboard Options › Update While Dragging: the area outside the artboards stays darker while
    /// the Artboard tool moves or resizes an artboard; off, it draws as usual until the drag ends.
    pub artboard_update_while_dragging: bool,
    /// Artboard Options › Convert to Artboards Offset, in points: how far outside an object's bounds
    /// Convert to Artboards puts each edge of its artboard; negative, how far inside.
    pub convert_to_artboards_offset: f64,
    /// Artboards Panel Click Selects the Artboard Tool: a plain click on an unlocked artboard's row in the
    /// Artboards panel also chooses the Artboard tool. Off (the default), the click makes the artboard active and
    /// keeps the tool in use.
    pub artboards_panel_selects_tool: bool,
    /// Show the transparency grid in documents without their own visibility choice.
    pub transparency_grid_by_default: bool,
    /// Use the application checkerboard colors and size for a visible transparency grid.
    pub transparency_grid_override: bool,
    pub transparency_grid_size: GridSize,
    pub transparency_grid_color1: String,
    pub transparency_grid_color2: String,
    /// General › Display Print Size at 100% Zoom (on by default): 100% shows an inch of the
    /// document in an inch of the display. A preferences file without the key reads as on.
    pub display_print_size: bool,
    pub double_click_to_isolate: bool,
    /// General › Show Clipped Art in Isolation Mode (off by default): on the canvas, the art that
    /// clipping paths hide of the isolated object shows dimmed, with the outlines of those paths.
    pub show_clipped_art_in_isolation: bool,
    /// General › Enter Isolation Mode Isolates the Active Layer When Nothing Is Selected (off by
    /// default): with this on, `object.isolate` with no `id` and no selection isolates the active
    /// (current) layer instead of failing, but only when the document has more than one top-level
    /// layer and no isolation mode is active. Off, it fails as before. An explicit `id` or a
    /// selection always wins.
    pub isolate_active_layer_when_nothing_selected: bool,
    /// General › Ungroup Keeps Clipping Masks (off by default): the default of `object.ungroup`'s
    /// `includeClipGroups` param, inverted. On, Ungroup leaves selected clip groups, and selected groups used as
    /// clipping paths, whole and selected;
    /// Object › Clipping Mask › Release still removes the mask.
    pub ungroup_keeps_clipping_masks: bool,
    pub transform_pattern_tiles: bool,
    pub scale_corners: bool,
    /// Scale Strokes & Effects.
    pub scale_strokes: bool,
    /// General › Scale Strokes in Symbol Instances (off by default): with Scale Strokes & Effects
    /// on, scaling a symbol instance also scales the strokes in its symbol's art, for that instance
    /// only ([`vectorcraft_doc::Node::art_stroke_scale`]). Off, they keep their weight.
    pub scale_symbol_art_strokes: bool,
    /// General › Trim Inner Stroke Lobes on Tight Curves (process-wide, off by default): where a
    /// stroke is wider than twice the radius a curve turns with, its inner side stops at the
    /// center of the turn when the trimmed outline can be filled. This applies on the canvas,
    /// in Outline Stroke and in exports ([`vectorcraft_render::effects::stroke::set_trim_inner_lobes`]).
    /// With trimming off, plain, solid, centered strokes paint up to half their width along the curve's normals.
    pub trim_inner_stroke_lobes: bool,
    /// General › Transform Again Follows Undo History: on, Undo and Redo also put back the
    /// transformation Object › Transform › Transform Again repeats as it was on the side of the
    /// step they go to, so Transform Again repeats the transformation the history now ends on.
    /// Off (the default), Undo and Redo leave it as the last transformation made.
    pub transform_again_follows_history: bool,
    /// 3D and Materials panel › Trace Strokes as Single Lines, beside Expand as Wireframes: on, a stroked shape gives its
    /// own path with Rotate and the solid inside its path with Extrude & Bevel and Inflate, with the
    /// exceptions of [`vectorcraft_render::effects::WireStrokes::SingleLines`]. Off (the
    /// default), it gives the edges of the band each stroke is outlined to. Revolve does not use it.
    pub wireframes_trace_strokes_as_lines: bool,
    pub zoom_with_mouse_wheel: bool,
    /// While Zoom with Mouse Wheel is off, Cmd/Ctrl-wheel scrolls sideways instead of zooming.
    pub ctrl_wheel_scrolls_sideways: bool,
    /// General › Alt Key Selects the Menu Bar (off by default; Windows and Linux). On, a lone Alt press
    /// gives the window's menu bar the keyboard, except while the canvas has it, and Alt with a
    /// letter opens its menu. Off, F10 and clicks still reach the menus, and a shortcut bound to Alt
    /// with a letter still runs. A preferences file without the key reads as off.
    pub alt_selects_menu_bar: bool,
    /// A horizontal drag on a numeric field or its label steps its value (#400).
    pub scrub_numeric_fields: bool,
    /// General › Show CMYK and Gray Percents as Whole Numbers (off by default; #12438). On, the CMYK and Gray percent
    /// fields show and take whole percents, and a color the Color panel's CMYK sliders convert to CMYK (such as a
    /// spectrum pick or a hex value) stores whole percents. Off, they show and take up to two decimals. Colors already
    /// in the document keep their values.
    pub whole_ink_percents: bool,
    /// General › Show Selection Count in Control Bar (off by default; #15375). On, when two or
    /// more objects are selected, the Control bar prefixes its object label with the selection
    /// count in parentheses (e.g. `(2) Mixed Objects`, `(5) Polygon`), counting each group as one
    /// object. Off, the label omits the count.
    pub show_selection_count_in_control_bar: bool,
    /// A two-finger rotation on a Mac trackpad turns the view about the pointer once it reaches 5°.
    pub trackpad_rotate_view: bool,
    /// Show a screen-aligned red cross (+) guide centered on the viewport while rotating the view
    /// (off by default).
    pub rotated_view_cross_guide: bool,
    /// Space pans with pointer motion alone instead of requiring a drag, off by default.
    pub pan_with_space_without_click: bool,
    /// A single-key tool shortcut held down chooses its tool until the key is let go, and then the
    /// tool active before comes back; a quick press chooses the tool for good.
    pub hold_tool_keys: bool,
    /// Hold shortcuts act (Edit › Keyboard Shortcuts › Hold Shortcuts, off by default): a key with a
    /// hold shortcut runs it when held for [`Self::key_hold_delay`], and its own shortcut when let go
    /// sooner. Off, every key runs on its press and the dialog shows no Hold column.
    pub hold_shortcuts: bool,
    /// Seconds a key with a hold shortcut must stay down before the hold shortcut runs (Hold
    /// Shortcut Delay, 0.2 to 1.0). VectorCraft's own default, 0.35.
    pub key_hold_delay: f64,
    /// Escape Deselects (VectorCraft's own, off by default): a plain Escape that has nothing else
    /// to end (a tool's edit, a drag, a mode, a rotated view or a full screen mode) deselects.
    pub escape_deselects: bool,
    /// With View › Show Bounding Box on, the bounding box stays visible while a drag moves the
    /// selection, and the shape tools that show it draw it around the shape being drawn. Off (the
    /// default), it hides during a move and while a shape is drawn, except that a Selection tool
    /// move with Real-time Drawing off still moves the box.
    pub bounding_box_while_moving_and_drawing: bool,
    /// General › Keep Bounding Box Square to the Page (VectorCraft's own, off by default): the
    /// bounding box, its handles, the reference point and the tools that act along the box are
    /// square to the page, also after a rotation. Objects keep the angle of their box, so turning
    /// it off shows the turned boxes again.
    pub bounding_box_stays_square: bool,
    /// General › Repeat › Show a Center Handle on Radial Repeats (VectorCraft's own, off by
    /// default). A selected radial repeat whose radius is above 0 shows a handle at the center of
    /// its circle. A drag that moves the center takes one undo step (`object.repeat.options` with
    /// `center`), and the instance count and radius stay the same.
    pub radial_repeat_center_handle: bool,
    /// General › Repeat › Select Only the Shapes When Releasing a Repeater (VectorCraft's own, off
    /// by default): the default of `object.repeat.release`'s `selectShapesOnly` param. On, Release
    /// selects each Repeater's shapes and leaves its boundary unselected. Off, it selects the
    /// shapes and the boundary, or the group that keeps the Repeater's effects or transparency.
    pub repeater_release_selects_shapes: bool,
    /// Offset for Paste / duplicate (Illustrator pastes to the view centre; we offset by this).
    pub paste_offset: f64,
    // Selection & Anchor Display
    pub selection_tolerance: f64,
    /// Selection-tool marquee: touching (default), enclosed, or screen drag direction.
    pub marquee_selection: String,
    pub object_selection_by_path_only: bool,
    pub select_blends_and_envelopes_by_art: bool,
    /// Off (the default), a selection tool click inside a closed path with no fill starts a
    /// marquee; on, it selects the path when no other object is hit there (#9175).
    pub select_inside_unfilled_shapes: bool,
    /// Select the objects the drawing and type tools and their click-to-size dialogs make (on by
    /// default); off, the selection from before stays.
    pub select_newly_drawn_objects: bool,
    /// Stored for older preferences files and scripts; nothing reads it. Shift+Alt with the Scissors
    /// tool always splits an open path's variable-width profile between the two pieces or rotates a
    /// closed path's profile, so widths stay in place.
    pub scissors_cut_width_profile: bool,
    /// Select an unselected path (or compound path) when the Width tool or its Width Point Edit
    /// dialog modifies its variable-width stroke (off by default); off, the selection from before
    /// stays.
    pub select_width_edited_paths: bool,
    /// Show the Width tool's start arrow, a triangle beside each closed subpath of a selected or
    /// hovered stroke with a width profile that drags where the profile starts. Off (the default),
    /// the tool does not draw it and it takes no clicks or drags; a start already set keeps drawing
    /// as it was set.
    pub width_tool_start_arrow: bool,
    /// On (the default), while the Selection tool is active, one object is selected and Global Edit
    /// is off, the canvas outlines the other objects Start Global Edit would take, except while a
    /// drag edits the document (a marquee does not). Off, they are outlined only while Global Edit
    /// is on.
    pub highlight_similar_objects: bool,
    pub snap_to_point_tolerance: f64,
    pub ctrl_click_selects_behind: bool,
    pub keep_drawing_tool_during_selection_hold: bool,
    pub zoom_to_selection: bool,
    /// Selection & Anchor Display › Arrow Keys Nudge Artwork After a Click in the Layers Panel (VectorCraft's own, off
    /// by default): a click on a row of the Layers panel leaves the arrow keys with the canvas, where they nudge the
    /// selected art. Off, they move the highlight through the rows. A click there that selects art leaves them with the
    /// canvas either way, and a click after it on the square or circle of a row with no art to select leaves them there
    /// unless Tab gave them to the rows in between.
    pub arrow_keys_nudge_after_layers_click: bool,
    pub move_locked_with_artboard: bool,
    /// Selection & Anchor Display › Keep Handle Angles When Reshaping Segments: the default of the
    /// `keepAngles` param of `path.reshapeSegment` and `object.blend.spine.reshapeSegment` (a curved
    /// segment dragged with Direct Selection, the Anchor Point tool or the Pen with Alt). On, both handles keep their
    /// directions and only change length; a handle pushed through its anchor makes that anchor a
    /// corner. Shift overrides this with perpendicular bending. Off (the default), they move with the drag.
    pub reshape_keeps_handle_angles: bool,
    /// Selection & Anchor Display › Bend Segments Most Near the Pointer: the default of the
    /// `nearPointer` param of the same commands. On, the handle nearer the grabbed point of a curved
    /// segment moves more; Keep Handle Angles and Shift win over it. Off (the default), both move alike.
    pub reshape_bends_near_pointer: bool,
    /// Selection & Anchor Display › Cmd/Ctrl-Drag Scales Both Handles in Proportion: on, a Direct
    /// Selection Cmd/Ctrl-drag of a direction handle scales both handles of its anchor by one
    /// factor, each on its own line. Off (the default), it mirrors the opposite handle.
    pub cmd_drag_scales_handles: bool,
    /// Selection & Anchor Display › Arrow Keys Move Selected Handles: on, an arrow key nudges the
    /// direction handles picked with Direct Selection or Shared Points. Off (the default), it
    /// moves the selected anchors or objects.
    pub arrow_keys_move_handles: bool,
    /// Selection & Anchor Display › Alt-Drag Keeps the Copy When Alt Is Released First: on, a drag
    /// that has shown a copy keeps it when Alt is let go before the mouse button. Off (the
    /// default), Alt at the release of the button decides between a copy and a move.
    pub alt_drag_keeps_copy: bool,
    /// Selection & Anchor Display › Draw the Reflect Axis with One Drag: on, a Reflect tool drag draws
    /// the axis from the point it starts on to the pointer. Off (the default), it draws the axis from
    /// the reference point.
    pub reflect_drag_draws_axis: bool,
    pub anchor_size: u32,
    pub handle_style: String,
    pub highlight_anchors_on_hover: bool,
    /// Selection & Anchor Display › Highlight Nearest Scissors Cut Point (off by default): while
    /// hovering with the Scissors tool, the nearest point a click could cut is highlighted even
    /// while the pointer is not on it.
    pub highlight_nearest_scissors_cut: bool,
    /// Selection & Anchor Display › Show Handles When Multiple Anchors Are Selected (off by default):
    /// off, only the direction handles of selected segments show and drag, and those of an anchor
    /// selected on its own with the ones that face it.
    pub show_handles_multiple_anchors: bool,
    /// Selection & Anchor Display › Hide Anchor Points with the Selection and Shape Tools (on by default): with the
    /// Selection tool and the tools that draw rectangles, ellipses, polygons and stars, objects selected whole show their
    /// outline and bounding box without anchor points.
    pub hide_anchors_with_selection_and_shape_tools: bool,
    /// Selection & Anchor Display › Mark the First Anchor of Selected Paths (off by default): a ring around the first
    /// anchor of each selected path, with every tool. While a tool draws on from an end of an open path, the ring marks
    /// its other end even if the path is unselected.
    pub mark_path_start: bool,
    pub hide_corner_widget_above: f64,
    pub pen_rubber_band: bool,
    pub curvature_rubber_band: bool,
    // Type
    pub type_size_increment: f64,
    pub tracking_increment: f64,
    pub baseline_shift_increment: f64,
    pub show_east_asian_options: bool,
    pub show_indic_options: bool,
    /// Type › Preview Warichu Settings as Values Change (VectorCraft's own, off by default): Warichu
    /// Settings opens with its Preview box on. The dialog's Preview box writes it back when the
    /// dialog closes.
    pub warichu_preview: bool,
    pub type_selection_by_path_only: bool,
    pub font_names_in_english: bool,
    pub auto_size_area_type: bool,
    /// Keep Point Type in Place When Changing Alignment (VectorCraft's own, off by default): the
    /// alignment buttons and shortcuts and the Paragraph panel's Reset Panel move point type so its
    /// longest line stays where it is (`text.setStyle`'s `keepPosition`); off, it stays on its anchor.
    pub keep_point_type_in_place: bool,
    pub font_preview: bool,
    /// Type › Show samples on white: the font menus draw each family's sample in dark type on a
    /// white area in every brightness (off by default).
    pub font_samples_on_white: bool,
    pub font_preview_size: String,
    pub recent_fonts_count: u32,
    pub missing_glyph_protection: bool,
    pub highlight_alternate_glyphs: bool,
    /// Type › Show Character Alternates: with a Type tool and one character selected, the canvas
    /// shows that character's alternate glyphs beside it (on by default).
    pub show_character_alternates: bool,
    /// Type › Highlight Substituted Fonts: on screen, text drawn in a substitute for a missing
    /// font is highlighted, in every document (on by default).
    pub highlight_substituted_fonts: bool,
    /// Type › Invert Colors Under Selected Text: text selected with a Type tool is highlighted by
    /// inverting the colors under it instead of a tint, where the window's renderer can (off by
    /// default).
    pub invert_text_selection: bool,
    pub placeholder_text: bool,
    /// Type › Start Lists From Typed Markers: a list marker and a space typed at the start of a
    /// paragraph start a list (on by default). Off, they stay as typed text.
    pub typed_lists: bool,
    // Units
    pub units_general: String,
    pub units_stroke: String,
    pub units_type: String,
    pub units_asian_type: String,
    /// Numbers Without Units Are Points: a number typed with no unit into a length field in picas
    /// is read in points (on by default; the reference app dims it unless a unit is Picas).
    pub numbers_without_units_are_points: bool,
    /// Smaller Steps for X, Y, W and H in Large Units (VectorCraft's own, off by default): X, Y, W and H in the
    /// Transform panel, the Properties panel, the Control bar and Crop Image step by 0.1 in Inches, Centimeters,
    /// Feet, Feet & Inches, Yards and Meters. Off, they step by one whole unit.
    /// The X and Y fields of selected ruler guides and the length fields in Artboard Options
    /// use the displayed unit's step with this preference on or off. They step by 0.1 in Inches,
    /// Centimeters, Feet, Feet & Inches, Yards and Meters, and by 1 in other units.
    pub transform_unit_steps: bool,
    /// Right-Click W or H to Choose a Unit (VectorCraft's own, off by default): the context menu of W and H lists the
    /// units in place of the text editing commands, and both fields show in the one picked. The document keeps its units.
    pub size_unit_menu: bool,
    pub dimension_options_per_document: bool,
    pub identify_objects_by: String,
    // Guides & Grid
    pub guide_color: String,
    pub guide_style: String,
    /// Lock Guides by Default: the app starts with View › Guides › Lock Guides on.
    pub lock_guides_by_default: bool,
    /// Artboard Guides with Cmd/Ctrl + Ruler Drag: Cmd/Ctrl held when a guide is dragged out of a
    /// ruler makes it a guide of the active artboard, or with the Artboard tool a canvas guide.
    pub cmd_ruler_drag_artboard_guides: bool,
    pub grid_color: String,
    pub grid_style: String,
    pub gridline_every: f64,
    pub grid_subdivisions: u32,
    pub grids_in_back: bool,
    pub show_pixel_grid: bool,
    // Smart Guides
    /// Allow View snapping during tool gestures without changing individual modes.
    pub allow_snapping: bool,
    /// Snap selection resizes to a size marked in the current document. `select.markSizeReference` turns it on, and
    /// `select.clearSizeReference` turns it off when no open document has a marked size left.
    pub snap_to_size_reference: bool,
    /// With Smart Guides on, snap to the edges and centers of the shown user slices.
    pub snap_to_slices: bool,
    pub smart_guide_color: String,
    pub alignment_guides: bool,
    pub object_highlighting: bool,
    pub transform_tools_guides: bool,
    pub construction_guides: bool,
    pub construction_angles: String,
    /// Angle Ticks for Type on a Path: with Smart Guides on, dragging a bracket of type on a
    /// circle or an ellipse shows angle ticks around it and snaps the bracket to them. Off by
    /// default.
    pub type_path_angle_ticks: bool,
    pub anchor_path_labels: bool,
    pub measurement_labels: bool,
    /// Kept for saved preferences and `prefs.set`; nothing reads it. Shift and Alt over a curve always show its normals
    /// with the Measure & Inspect tool.
    pub measure_curve_normals: bool,
    /// Measure & Inspect Tool Options › Curve Normal Divisions: the equal steps of a segment that Shift shows normals at.
    pub measure_curve_normal_divisions: u32,
    pub spacing_guides: bool,
    pub drawing_spacing_guides: bool,
    pub distance_guides: bool,
    pub rotation_angle_ticks: bool,
    /// Smart Guides › Ctrl Locks the Rotation Line to an Axis: with Smart Guides on and this on,
    /// holding Ctrl with the Rotate tool locks the line from the reference point to the pointer to
    /// the nearest horizontal or vertical direction. Off by default.
    pub rotation_ctrl_axis_lock: bool,
    /// Angle Tick Step: the degrees from one tick of `rotation_angle_ticks` to the next
    /// ([`rotation_step`]).
    pub rotation_tick_step: f64,
    /// Shift Step While Rotating: the degrees a rotation drag with Shift held turns in, with Smart Guides on or off.
    pub rotation_shift_step: f64,
    pub rotation_level_guides: bool,
    pub snap_to_last_location: bool,
    /// A selection dragged from inside its art lands its nearest anchor or edge on other paths.
    pub snap_moved_nearest: bool,
    /// The outline of a dragged selection lands tangent to other paths while `snap_tangent` is on.
    pub snap_moved_tangent: bool,
    pub snap_active_artboard_only: bool,
    pub snap_isolated_group_only: bool,
    /// With Snap to Grid enabled, a plain arrow key moves artwork to the next gridline.
    pub snap_keyboard_nudges_to_grid: bool,
    pub force_snap_to_grid: bool,
    /// Prefer nearby artwork and Smart Guide targets when grid snapping is enabled.
    pub prefer_snap_targets_over_grid: bool,
    pub snapping_tolerance: f64,
    pub snap_tangent: bool,
    pub snap_perpendicular: bool,
    // Slices
    pub show_slice_numbers: bool,
    pub slice_line_color: String,
    // Hyphenation
    /// Default Language: the BCP 47 tag of the language new type takes when its document's language
    /// is the default ([`vectorcraft_doc::setup::LANGUAGES`]).
    #[serde(deserialize_with = "language_tag")]
    pub hyphenation_language: String,
    pub hyphenation_exceptions: String,
    /// Type › Options › Additional Fonts Folder: a folder (read with its subfolders) whose fonts
    /// are listed and used as if installed (#683); empty for none.
    pub fonts_folder: String,
    /// Set once a caller confined to automation roots chose the folder in `fonts_folder`.
    /// Not a preference a caller sets or sees: [`Session::apply_prefs`](crate::Session::apply_prefs)
    /// keeps it with the folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fonts_folder_confined: Option<ConfinedFolder>,
    /// Type › Fonts › Load fonts from the document's Fonts folder: a document that opens without
    /// some of its fonts uses the exact matches in the Fonts folder next to it while it is open
    /// ([`crate::cmd::documentfonts`]). Off by default.
    pub load_document_fonts: bool,
    // Plug-ins & Scratch Disks
    pub plugins_folder: String,
    /// `fonts_folder_confined` for `plugins_folder`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugins_folder_confined: Option<ConfinedFolder>,
    /// Look Inside ZIP Archives: Install Plug-in… also offers `.zip` files, and `plugin.install`
    /// and `plugin.inspect` read the `.wasm` or `.vcplugin` plug-in an archive holds. Off by default.
    pub plugin_zip_archives: bool,
    /// Plug-in Instruction Budget: the instructions each object filter run gets, from
    /// `plugin.run`, a plug-in command and the app alike. Live effects, exporters and importers
    /// keep their own budgets.
    pub plugin_instruction_budget: PluginBudget,
    pub scratch_primary: String,
    pub scratch_secondary: String,
    // User Interface
    pub ui_brightness: String,
    /// User Interface › Accent Color: the colour of what is on, chosen or focused.
    pub ui_accent: String,
    /// User Interface › Color Scheme: "modern" (with the accent above) or "classic" (neutral
    /// greys and a blue accent, the default).
    pub ui_color_scheme: String,
    /// User Interface › Contrast: "standard" (the default) or "high" contrast for interface chrome, or "system" for the
    /// contrast the system's settings ask for.
    pub ui_contrast: String,
    /// User Interface › Panel Dividers: the lines between the sections of panels and between the groups of the bars,
    /// "gray" (the default), "tint" (toned with the accent color) or "glow" (a soft glow in the accent color; the bars
    /// and upright lines show it as "tint"). With high contrast it has no effect.
    pub panel_dividers: String,
    /// User Interface › Underline Labels That Open a Panel: a line under the labels of the Control bar and the panels
    /// that open a panel or more settings, such as "Stroke:" and "Style:". On by default. Off, a label shows its line
    /// only while the pointer is over it or it has the keyboard focus. With high contrast the labels keep their line.
    pub underline_panel_labels: bool,
    pub canvas_color: String,
    /// User Interface > Show Artboard Shadows: draw the shadow around each artboard in normal Preview.
    pub show_artboard_shadows: bool,
    pub auto_collapse_icon_panels: bool,
    /// User Interface › Panels and Tools: open the Contextual Task Bar's Fill and Stroke palette at the chip.
    pub task_bar_paint_popover: bool,
    /// User Interface › Panels and Tools › Hide Snapping Controls in the Status Bar (off by default): the status bar
    /// leaves out its Smart Guides, Snap to Point and Snap to Grid buttons and its Smart Guides and Snapping menus.
    pub hide_status_bar_snapping: bool,
    /// User Interface › Panels and Tools › Show Render Times in the Status Bar (off by default): the status bar shows the
    /// time of the last canvas render, the time of the last interface frame and the frame rate.
    pub show_status_bar_timings: bool,
    /// User Interface › Panels and Tools › Hide Snap Options in the Properties Panel (off by default): the Properties
    /// panel leaves out the Snap Options section it shows with nothing selected.
    pub hide_properties_snap_options: bool,
    /// Swatches panel menu › Open Swatch Color Groups as Folders (off by default): the Swatches panel
    /// and the Fill and Stroke Swatches popovers show each color group as a folder that a click or Enter opens, with
    /// Back to return. Off, every color group shows its folder row followed by its swatches, all groups at once.
    pub swatch_group_folders: bool,
    /// User Interface › Show Tool Group Labels: the toolbar's group names (Select, Shapes, Draw…);
    /// off (as it ships, #1736), the tools run on from group to group with nothing between them.
    pub tool_group_labels: bool,
    /// User Interface › Torn-Off Tool Groups in a Row: a tool group torn off a toolbar opens as one row of tools. Off by
    /// default, a strip opens as one column. A strip that is already open keeps its layout.
    pub tool_strips_in_row: bool,
    /// User Interface › Add Tool… Menu in Submenus lists the tools in an Add Tool submenu, one submenu per heading, beside
    /// Add Command and Add Menu Item (the default). Off, the menu lists every tool itself.
    pub add_tool_submenus: bool,
    /// User Interface › Tool Icons: "classic" (the default), pictures based on the tools' icons in 0.24,
    /// or "current", this version's pictures, which the toolbar, its flyouts, tool cards and the command palette show.
    pub ui_tool_icons: String,
    /// User Interface › Tool Icon Size: "regular" (the default), "large" or "extraLarge". The tool buttons of every
    /// toolbar and their icons grow together, without UI Scaling.
    pub tool_icon_size: String,
    pub open_documents_as_tabs: bool,
    pub large_tabs: bool,
    /// User Interface › Document Tabs › Compact Tabs. Off by default. Makes standard-size document tabs and panel tabs
    /// shorter to save vertical space; Large Tabs keep their height.
    pub compact_tabs: bool,
    /// User Interface › Document Tabs › Regular-Width Tab Titles. Off by default. This changes document tab titles
    /// to the semibold label face on builds that embed the condensed tab-title face.
    pub regular_width_tab_titles: bool,
    /// Use fixed labels with checkmarks for menu rows that toggle a state.
    pub menu_toggle_checkmarks: bool,
    /// User Interface › Menus › Show All Panels in One List. Moves items from Color Tools, Object Tools, Images,
    /// Output, Web and Scripting, and Artwork Libraries to the top level of Window, along with the bars in Toolbars
    /// and Fonts and Retype in Type. Off by default.
    pub window_panels_in_one_list: bool,
    pub ui_scaling: f64,
    pub scale_cursor_with_ui: bool,
    /// Opacity percentage (`0.0..=100.0`) for non-isolated artwork in isolation mode (default `50.0`).
    pub isolation_dim_opacity: f64,
    /// UI language: `auto` (follow the system locale) or a language code such as `en`, `zh-hant`.
    /// The list of languages belongs to the shell (`ui-egui` i18n); an unknown code reads as `auto`.
    pub interface_language: String,
    /// User Interface › Direction: `language` (the default) lays the interface out in the direction of its
    /// language, right to left for Arabic, Hebrew and Persian; `ltr` and `rtl` choose one direction for every
    /// language. An unknown value reads as `language`.
    pub ui_direction: String,
    /// Windows and Linux: use the system's title bar and window buttons instead of the app bar
    /// acting as the title bar (tiling window managers, desktops that draw their own decorations).
    /// Read when the app starts. macOS always uses the system's.
    pub system_title_bar: bool,
    /// Linux and the BSDs: draw the app bar as the title bar in sessions where the desktop draws
    /// the frame (X11, Wayland compositors with server-side decorations, XWayland), as on GNOME.
    /// Read when the app starts; `system_title_bar` and `VECTORCRAFT_TITLEBAR` set to `app`, `system` or `desktop` take
    /// precedence over it. The Preferences window shows both preferences as one choice, Title Bar.
    pub app_title_bar: bool,
    // Performance
    pub gpu_performance: bool,
    pub animated_zoom: bool,
    /// Which graphics processor the desktop app asks for at startup (it takes effect after a
    /// restart): `automatic`, `lowPower` (the integrated GPU on hybrid-graphics machines) or
    /// `highPerformance` (the discrete one). The canvas is rasterized on the CPU and only
    /// composited on the GPU, so the integrated GPU is plenty; presenting from the discrete GPU
    /// through the integrated one made some hybrid laptops flicker (#306). Automatic is power
    /// saving on Windows and macOS and the system's default GPU elsewhere, the one the desktop
    /// runs on: a Wayland compositor may not show frames from another GPU (#502). Single-GPU
    /// machines are unaffected.
    pub gpu_preference: String,
    /// The desktop app's window presents without vsync, with frames capped at 240 a second (#6013).
    /// Read at startup (it takes effect after a restart); `--present-mode` and
    /// `VECTORCRAFT_PRESENT_MODE` take precedence over it.
    pub low_latency_drawing: bool,
    pub history_states: u32,
    pub real_time_drawing: bool,
    /// Rasterizer worker threads; -1 = automatic.
    pub render_threads: i32,
    /// Linux: `automatic` opens the window on the session's display server, or through XWayland on
    /// a Wayland session when a pen is attached (#4967); `x11` opens it through XWayland on a
    /// Wayland session, where dropped files arrive (#1151); `x11WithPen` opens it through XWayland
    /// only when a pen is attached (#2028). Read when the app starts.
    pub linux_display_server: String,
    /// The desktop canvas converts its sRGB into the ICC profile of the display that shows the
    /// window, where the system doesn't (Windows without Advanced Color, X11). Display only: it
    /// changes no document, proof or export.
    pub monitor_profile_display: bool,
    // File Handling
    pub background_save: bool,
    pub background_export: bool,
    /// File Handling › Show Raster Options in Export As. Off by default.
    pub export_as_raster_options: bool,
    /// Export for Screens › More Options: the dialog also shows Export
    /// Preset with Save and Delete buttons, Folders (all five folder modes, in place of Create
    /// Sub-folders), Insert for the filename pattern's tokens, Start at, an Example of the first
    /// file's name and the Preset list of the format rows. Off by default; off, the dialog shows
    /// only its standard controls.
    pub export_for_screens_extended: bool,
    /// File › Export Selection… makes one asset per object; an object inside another selected
    /// object is part of that object's asset. The default for `multiple` when `file.exportSelection`
    /// is run without that parameter. It has no row in the Preferences window: File › Export
    /// Selection as Multiple Assets… makes one asset per object whatever it says. Off by default.
    pub export_selection_per_object: bool,
    /// File Handling › Warn When Type Runs Over an Artboard's Edge: an export that crops to its
    /// pages or artboards (PDF, EPS and SVG of chosen artboards, EMF, HP-GL, the raster formats)
    /// warns about the type whose glyphs run over the edge of one, as the part past the edge isn't
    /// drawn, naming the objects (#3784). Off by default; off, no type is measured.
    pub warn_type_over_artboard_edge: bool,
    pub autosave_recovery: bool,
    pub autosave_interval: u32,
    pub recovery_folder: String,
    pub recovery_off_for_complex: bool,
    /// File Handling › Save Changes to File Automatically: the desktop app saves the document in
    /// front to its own `.vectorcraft` file every [`Prefs::save_to_file_interval`] minutes while it
    /// has unsaved changes (off by default). Documents without a file, in another format, converted
    /// or recovered are left for File › Save.
    pub save_to_file_automatically: bool,
    /// Minutes between the saves [`Prefs::save_to_file_automatically`] makes.
    pub save_to_file_interval: u32,
    pub recent_files_count: u32,
    pub low_res_proxy_eps: bool,
    /// File Handling › Use fonts embedded in imported PDFs: type in a font a PDF embeds and this
    /// machine lacks is drawn in the file's own glyphs (on by default); off, it is set in the
    /// fallback font with the missing-font warning (#4568).
    pub pdf_import_embedded_fonts: bool,
    /// File Handling › Use standard sizing when opening SVG files.
    pub svg_import_standard_sizing: bool,
    /// File Handling › Display Bitmaps as Anti-aliased Images in Pixel Preview: smooths images
    /// (except images marked pixelated, such as envelope images made with Anti-Alias off) while Pixel Preview draws its own pixel raster (the view zoomed above one screen pixel per
    /// document pixel and the region within the largest texture side); otherwise
    /// `smooth_bitmaps` applies, in Pixel Preview too.
    pub anti_aliased_bitmaps: bool,
    /// File Handling › Display Bitmaps as Anti-aliased Images: placed and embedded bitmaps drawn
    /// larger than their pixels are smoothed; off, the default, each of their pixels shows as a
    /// hard-edged square (#10712). It applies whenever Pixel Preview does not draw its own pixel
    /// raster; while it does, `anti_aliased_bitmaps` applies.
    pub smooth_bitmaps: bool,
    pub update_links: String,
    /// PDF Text: what the text of a PDF opened, or placed embedded, from the app becomes when the
    /// open or place does not say (`text`: editable type in the file's fonts; `outlines`: the glyph
    /// outlines the file draws). The app sends it as `textAsDefault`, which applies to PDF pages
    /// imported from `.ai` files only when `pdf_text_as_for_ai` is enabled, never to `.ait` files,
    /// to a PDF saved with an editor's copy of its art or with Preserve Editing, or
    /// to a linked page. The Import PDF dialog starts from it for a PDF and keeps a choice the user
    /// picked there.
    pub pdf_text_as: String,
    /// Apply the PDF text choice to .ai files when their artwork is imported from PDF pages.
    pub pdf_text_as_for_ai: bool,
    // Clipboard Handling
    pub copy_as_svg: bool,
    /// On Copy: PDF: Copy and Cut also give other apps a PDF of the art (on by default). Saved
    /// preferences keep the value they were saved with.
    pub copy_as_pdf: bool,
    pub copy_aicb: bool,
    pub aicb_mode: String,
    pub paste_text_formatting: String,
    // Appearance of Black
    pub black_on_screen: String,
    pub black_output: String,
    // Devices
    pub touch_workspace: bool,
    pub touch_gestures: bool,
    // Graphic Styles panel
    /// Override Character Color: a graphic style applied to type replaces its characters' fill
    /// and stroke with the style's fills and strokes.
    pub override_char_color: bool,
    // Pattern editing
    /// Object → Pattern → Tile Edge Color (`#rrggbb`): the tile edge and swatch bounds in pattern
    /// editing mode.
    pub pattern_tile_edge_color: String,
    /// Eyedropper Options (`eyedropper.setOptions`; a preference group, see
    /// [`cmd::prefscmds::PREF_GROUPS`]).
    pub eyedropper: EyedropperOptions,
    /// Pathfinder panel › Pathfinder Options (`object.pathfinder.options`; a preference group, see
    /// [`cmd::prefscmds::PREF_GROUPS`]).
    pub pathfinder: PathfinderOptions,
    /// Character panel › Show Snap to Glyph Options: which guides View › Snap to Glyph gives
    /// (`view.snapToGlyph.options`; a preference group, see [`cmd::prefscmds::PREF_GROUPS`]).
    pub glyph_snap: vectorcraft_tools::GlyphSnap,
    /// Pixel Snapping Options: whether View › Snap to Pixel snaps drawing, moving and scaling
    /// (`view.snapToPixel.options`; a preference group, see [`cmd::prefscmds::PREF_GROUPS`]).
    pub pixel_snap: vectorcraft_tools::PixelSnap,
    /// Edit → Transparency Flattener Presets: the user's presets (the built-in ones aren't stored).
    /// Not a `prefs.set` key or group (resetting the preferences keeps them): `flattener.presets.*`
    /// edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub flattener_presets: Vec<cmd::FlattenerPreset>,
    /// Image Trace panel › Manage Presets: the user's tracing presets (the built-in ones aren't
    /// stored). Not a `prefs.set` key or group (resetting the preferences keeps them):
    /// `imageTrace.presets.*` edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub trace_presets: Vec<cmd::TracePreset>,
    /// Gradient panel › Presets: the user's saved gradients (the built-in presets aren't stored).
    /// A local library, not a Preferences dialog field: resetting the preferences keeps it;
    /// `gradient.presets.*` edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub gradient_presets: Vec<cmd::GradientPreset>,
    /// Width profiles saved to the Stroke panel's Profile list (`stroke.widthProfile.*`). Not a
    /// Preferences dialog field, so it has no [`cmd::prefscmds::PREF_SPECS`] row.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub width_profiles: Vec<vectorcraft_doc::SavedProfile>,
    /// The order of the Profile list's rows after Uniform (`stroke.widthProfile.move`): built-in ids and saved
    /// profile names. Empty is the default order, the built-ins and then the saved profiles. Not a Preferences
    /// dialog field, so resetting the preferences keeps it; Reset Profiles clears it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub width_profile_order: Vec<String>,
    /// General → Use Japanese Crop Marks: the style of Create Trim Marks and Effect → Crop Marks.
    pub japanese_crop_marks: bool,
    /// Appearance panel → New Art Has Basic Appearance (on): new art takes one fill and stroke;
    /// off, the whole appearance of the last selection (`appearance.setNewArtBasic`).
    pub new_art_basic: bool,
    /// The Color Themes panel's saved themes (`colorTheme.*`): a local library, not a Preferences
    /// dialog field, so it has no [`cmd::prefscmds::PREF_SPECS`] row and resetting keeps it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub color_themes: Vec<cmd::colortheme::ColorTheme>,
    /// New Document → Saved: the user's document presets (`file.newPresets.save`). A local
    /// library, not a Preferences dialog field: resetting the preferences keeps it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub new_doc_presets: Vec<cmd::newdoc::DocSettings>,
    /// New Document → Recent: the settings of the last documents made (newest first).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_new_docs: Vec<cmd::newdoc::DocSettings>,
    /// Edit → PDF Presets: the user's presets (the built-in ones aren't stored). A local library,
    /// not a Preferences dialog field: resetting the preferences keeps it; `pdf.preset.*` edit it.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        serialize_with = "crate::cmd::pdfcmds::untagged_presets::serialize",
        deserialize_with = "crate::cmd::pdfcmds::saved_presets"
    )]
    pub pdf_presets: Vec<vectorcraft_pdf::PdfPreset>,
    /// File → Export for Screens: the user's batch export presets (`document.exportPresets.*`;
    /// the built-in ones aren't stored). A local library, not a Preferences dialog field.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screen_export_presets: Vec<cmd::fileio::ScreenExportPreset>,
    // File Handling (continued)
    /// Where Save as Template and New from Template start ("" = `Documents/VectorCraft Templates`).
    pub templates_folder: String,
    /// File Handling → Use System Defaults for Edit Original (#5236): Links panel › Edit Original
    /// opens a linked file in the system's default app for it; off, in the app that made it
    /// (PhotoCraft for a raster image, where it is installed; the system's app otherwise).
    pub edit_original_system_defaults: bool,
    /// Open older native files as "<name> [Converted]" so Save asks for a new name.
    pub append_converted: bool,
    /// File Handling → Use Compression: native saves are gzip-compressed (`document.save
    /// {compress}` overrides it).
    pub use_compression: bool,
    /// File Handling → Show App Icon Instead of Artwork in File Explorer (Windows desktop app, off
    /// by default): File Explorer and the file dialogs show the app icon for native documents and
    /// templates instead of a picture of the first artboard. The desktop app carries it to the
    /// Explorer thumbnail handler (`apps/vectorcraft/src/windows_explorer_icons.rs`).
    pub explorer_app_icon: bool,
    /// File Handling → Save Files Opened by the Host Page Back Under Their Name (web): a document
    /// the hosting page opens keeps the file's name, so Save writes it back under that name in its
    /// format when that format saves back; off, the document opens untitled and its first Save asks.
    pub host_save_in_place: bool,
    /// Save for Web: the user's presets (the built-in ones aren't stored). A local library, not a
    /// Preferences dialog field: resetting the preferences keeps it; `webExport.presets.*` edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub web_export_presets: Vec<cmd::webexport::WebPreset>,
    /// The VectorCraft Options a native Save or Save As used last (Preview, Embed ICC Profiles,
    /// Create PDF-Compatible File…; not the artboards it picked, nor Use Compression, which its
    /// preference decides, nor the format version): `file.formatOptions` offers them for a
    /// document not yet saved as a native file. Not a Preferences dialog field.
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub native_save_options: serde_json::Map<String, serde_json::Value>,
    /// Save for Web: the settings the dialog opens on (`webExport.settings`); none until set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_export_settings: Option<cmd::webexport::WebSettings>,
    /// Edit → Print Presets: the user's presets ([Default] isn't stored). A local library, not a
    /// Preferences dialog field: resetting the preferences keeps it; `print.presets.*` edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub print_presets: Vec<cmd::printpresets::PrintPreset>,
    /// Repeater Geometry presets available to every drawing.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub repeater_presets: std::collections::BTreeMap<String, vectorcraft_doc::repeater::RepeaterGrid>,
    /// The paper (`media`, `width`, `height`) that `print.setup` kept last, from the Print dialog's
    /// Print or Done or a script: a document with no print settings of its own prints on it
    /// ([`crate::Session::first_print_settings`]). Not a Preferences dialog field.
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub last_print_paper: serde_json::Map<String, serde_json::Value>,
    /// The choices the Export for Screens window was last accepted with
    /// ([`crate::Session::keep_screen_export`]): the window opens on them in a document that has no
    /// export settings of its own. `tab`, `view` and `documentFolder` (Export to the Document's
    /// Folder) hold for every document. Not a Preferences dialog field.
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub last_screen_export: serde_json::Map<String, serde_json::Value>,
    /// Constrain Width and Height Proportions: the link between W and H in the Transform panel,
    /// the Properties panel and the Control bar (their size fields pass `proportional` to
    /// `object.setBounds`), and in the Pattern Options panel (to `pattern.options`).
    pub constrain_proportions: bool,
    /// One Corner Radius field sets every corner of a live rectangle (off: a field per corner).
    pub single_corner_radius: bool,
    /// The Transform panel menu's Transform Object Only / Transform Pattern Only / Transform Both
    /// (`object`, `pattern`, `both`): what the panel's fields, flips and menu flips transform
    /// (they pass `objects` and `patterns` to the transform commands). `default` (and any other
    /// value), until one is chosen: they pass neither, so patterns follow General › Transform
    /// Pattern Tiles (`transformPatternTiles`), as before the menu acted.
    pub transform_panel_patterns: String,
    /// The Transform panel menu's Use Registration Point for Symbol: with one symbol instance
    /// selected, the panel and the Properties panel's Transform section measure and transform it
    /// from its symbol's registration point instead of the reference point.
    pub use_registration_point_for_symbol: bool,
    /// The Transform panel menu's Show on Shape Creation: drawing a shape with the Rectangle,
    /// Rounded Rectangle, Ellipse, Polygon, Star or Line Segment tool (a drag or OK in the tool's
    /// dialog, also on the active perspective plane), a shape the Shaper tool recognizes, or running
    /// one of [`crate::DRAWS_SHAPE`], shows the Transform panel.
    pub show_on_shape_creation: bool,
    /// The tools' persistent options by store (a tool id, or a store a family shares: `liquify`
    /// holds the Liquify tools' Global Brush Dimensions), see [`vectorcraft_tools::settings`]:
    /// kept across tool switches and saved with the preferences. Not a Preferences dialog field:
    /// resetting the preferences keeps them; `tool.setOption` edits them.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tool_settings: std::collections::BTreeMap<String, serde_json::Map<String, Value>>,
    /// The version of [`Self::tool_settings`]: [`TOOL_SETTINGS_VERSION`] once this version stores
    /// or updates a tool setting, 0 while none is stored and in preferences saved without one.
    /// [`Prefs::migrate_tool_settings`] updates older tool settings once. Not a Preferences dialog
    /// field: resetting the preferences keeps it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tool_settings_version: u32,
    /// The version of the defaults these preferences were saved with: [`DEFAULTS_VERSION`], or 0
    /// when they were saved without one. [`Prefs::migrate_defaults`] updates older ones once. Not a
    /// Preferences dialog field: resetting the preferences keeps it.
    #[serde(default)]
    pub defaults_version: u32,
    /// View → Perspective Grid presets: the user's (the built-in ones aren't stored). A local
    /// library, not a Preferences dialog field: resetting the preferences keeps it;
    /// `perspective.presets.*` edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub perspective_presets: Vec<vectorcraft_tools::distort::perspective::GridDefinition>,
    /// View › Guides › Guide Grid presets: the user's (the built-in ones aren't stored). A local
    /// library, not a Preferences dialog field: resetting the preferences keeps it;
    /// `guide.gridPresets.*` edit it.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "named_presets")]
    pub guide_grid_presets: Vec<crate::cmd::guide_grid::GuideGridPreset>,
    /// Blend Options set with no blend selected: what new blends start with
    /// (`object.blend.options`; none: Smooth Color, Align to Page). A tool setting, not a
    /// Preferences dialog field: it has no [`cmd::prefscmds::PREF_SPECS`] row and resetting the
    /// preferences keeps it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend_options: Option<vectorcraft_doc::live::BlendDefaults>,
    /// Perspective Grid Options (double-click the Perspective Grid tool): whether the Plane
    /// Switching Widget shows and where (`perspective.widget.options`).
    pub perspective_widget: vectorcraft_tools::distort::perspective::widget::WidgetOptions,
    /// What names and codes in other apps' shortcut sets stand for, as the user confirmed them on
    /// import (`importMatches.*`). A local library, not a Preferences dialog field: resetting the
    /// preferences keeps it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub import_matches: Vec<cmd::importmatches::ImportMatch>,
    /// The values scripts store with `app.preferences` under keys that are not VectorCraft
    /// preferences. Not a Preferences dialog field: it has no [`cmd::prefscmds::PREF_SPECS`] row,
    /// and resetting the preferences keeps it.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub script_preferences: std::collections::BTreeMap<String, ScriptPreference>,
}

/// A folder preference's value chosen by a caller confined to automation roots, saved with the
/// preferences: after a restart too, the app reads only what is inside the folder, not what links
/// in it lead to elsewhere.
///
/// Once a preference has had such a value it keeps a record, which names the folder it is about. A
/// saved record about another folder than the saved preference (two windows saved one each) shows
/// that who chose the folder isn't known, and the folder is not read until it is set again.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConfinedFolder {
    /// The preference's value, trimmed.
    folder: String,
    /// Where the folder was when it was chosen, its links followed. Empty when that is not known.
    real: String,
    /// The folder was set without roots after a confined caller had set one: it isn't confined.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    lifted: bool,
}

impl ConfinedFolder {
    /// `folder`, trimmed, as a confined caller chooses it; `real`: where the check of its roots
    /// found it.
    pub(crate) fn chosen(folder: &str, real: Option<&std::path::Path>) -> Self {
        let real = real.and_then(|p| p.to_str()).unwrap_or_default();
        Self { folder: folder.to_string(), real: real.to_string(), lifted: false }
    }

    /// `folder`, trimmed, set without roots in place of a folder a confined caller chose.
    pub(crate) fn lifted(folder: &str) -> Self {
        Self { folder: folder.to_string(), real: String::new(), lifted: true }
    }

    /// Whether this is about the preference value `folder`, trimmed.
    pub(crate) fn is_for(&self, folder: &str) -> bool {
        std::path::Path::new(&self.folder) == std::path::Path::new(folder)
    }

    /// The roots to read the folder with: they refuse the folder itself once a link leads it
    /// elsewhere, and when where it was is not known. `None`: it isn't confined, or no folder is
    /// set.
    pub(crate) fn roots(&self) -> Option<std::sync::Arc<crate::file_access::AutomationRoots>> {
        (!self.lifted && !self.folder.is_empty()).then(|| crate::file_access::AutomationRoots::reading(std::path::Path::new(&self.real)))
    }

    /// [`ConfinedFolder::roots`] when `folder` is this folder, however its path is written: with
    /// `..` parts, through a link, or in other letter case where that names the same folder. A path
    /// that can't be looked up may be this folder, so it gets the roots too.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn roots_for(&self, folder: &str) -> Option<std::sync::Arc<crate::file_access::AutomationRoots>> {
        use crate::file_access::{resolve, same_folder};
        let roots = self.roots()?;
        let same = |given: std::path::PathBuf| {
            same_folder(&given, std::path::Path::new(&self.real)) || resolve(&self.folder).is_ok_and(|now| same_folder(&given, &now))
        };
        let other = !self.is_for(folder) && resolve(folder).is_ok_and(|given| !same(given));
        (!other).then_some(roots)
    }

    /// [`ConfinedFolder::roots_for`] for a caller confined to `here`, whose roots found `folder` at
    /// `given`, its links followed. The saved folder is compared as text, then looked up only where
    /// `here` allows it. When it can't be compared, the roots hold `given` alone: the folder may be
    /// this one, so links in it lead nowhere else.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn roots_within(
        &self,
        folder: &str,
        given: &std::path::Path,
        here: &crate::file_access::AutomationRoots,
    ) -> Option<std::sync::Arc<crate::file_access::AutomationRoots>> {
        use crate::file_access::{Access, AutomationRoots, same_folder, same_path};
        let roots = self.roots()?;
        let real = std::path::Path::new(&self.real);
        if self.is_for(folder) || same_path(given, real) {
            return Some(roots);
        }
        let mut compared = true;
        // A place that was not known when the folder was set has nothing to compare.
        for saved in [real, std::path::Path::new(&self.folder)].into_iter().filter(|p| !p.as_os_str().is_empty()) {
            match here.locate_saved(saved, Access::Read) {
                Some(now) if same_folder(given, &now) => return Some(roots),
                Some(_) => {}
                None => compared = false,
            }
        }
        (!compared).then(|| AutomationRoots::reading(given))
    }
}

/// A value a script stored with `app.preferences`, with the type it was stored as. Two real
/// values are equal when their bits are, so 0 and -0 differ.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptPreference {
    Boolean(bool),
    Integer(i64),
    Real(f64),
    String(String),
}

impl PartialEq for ScriptPreference {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Boolean(a), Self::Boolean(b)) => a == b,
            (Self::Integer(a), Self::Integer(b)) => a == b,
            (Self::Real(a), Self::Real(b)) => a.to_bits() == b.to_bits(),
            (Self::String(a), Self::String(b)) => a == b,
            _ => false,
        }
    }
}

/// The default Hold Shortcut Delay, in seconds (VectorCraft's own value).
pub const KEY_HOLD_DELAY: f64 = 0.35;
/// The range of the Hold Shortcut Delay, in seconds.
pub const KEY_HOLD_DELAY_RANGE: (f64, f64) = (0.2, 1.0);

/// The range of the Convert to Artboards Offset, in points (VectorCraft's own values).
pub const CONVERT_TO_ARTBOARDS_OFFSET_RANGE: (f64, f64) = (-1296.0, 1296.0);

/// The version of the tool settings these preferences write ([`Prefs::tool_settings_version`]).
/// Version 1 makes Color Swatches the Shape Builder's Pick Color From.
pub const TOOL_SETTINGS_VERSION: u32 = 1;

/// The version of the defaults these preferences are saved with ([`Prefs::defaults_version`]).
/// Version 1 turns Display Bitmaps as Anti-aliased Images off. Version 2 sets both rows of
/// Appearance of Black to rich black. Version 3 turns Add Tool… Menu in Submenus on.
pub const DEFAULTS_VERSION: u32 = 3;

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// A saved preference that [`Prefs::from_saved`] could not read whole.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnreadPreference {
    /// The preference's key.
    pub key: String,
    /// The entries left out of a list, a map or a group of options, which keeps its other entries, if
    /// any: a list entry's `name`, or its place (`#2` is the second) when it has none, and the key of
    /// any other entry. Empty when the saved value was replaced whole.
    pub entries: Vec<String>,
}

impl Prefs {
    /// The angle ticks' step in use, in degrees: 5 when `rotation_tick_step` holds a number that `prefs.set` refuses.
    pub fn tick_step(&self) -> f64 {
        rotation_step::valid_or(self.rotation_tick_step, rotation_step::DEFAULT_TICK)
    }

    /// Shift's step of a rotation drag in use, in degrees: 45 when `rotation_shift_step` holds a number that `prefs.set`
    /// refuses.
    pub fn shift_step(&self) -> f64 {
        rotation_step::valid_or(self.rotation_shift_step, rotation_step::DEFAULT_SHIFT)
    }

    /// The preferences saved as `saved`, and those whose value is not one the preference can hold
    /// (text for a switch, say, or a number outside the preference's range). A list, a map or a group
    /// of options keeps the entries that can be read; any other such preference gets its default, and
    /// the others are read as they are. A record of who chose a folder
    /// ([`cmd::prefscmds::CONFINED_FOLDERS`]) that can't be read becomes one about no folder, so the
    /// folder saved with it is not read until it is set again. A version
    /// ([`Self::tool_settings_version`], [`Self::defaults_version`]) that can't be read is the
    /// current one, so no saved value is updated as if it were older.
    pub fn from_saved(saved: &serde_json::Map<String, Value>) -> (Self, Vec<UnreadPreference>) {
        if let Some(prefs) = Self::read_whole(saved.clone()) {
            return (prefs, vec![]);
        }
        let mut unread = vec![];
        let mut read = saved.clone();
        read.retain(|key, value| {
            if Self::can_read(key, value.clone()) {
                return true;
            }
            let (instead, entries) = match key.as_str() {
                "toolSettingsVersion" => (Some(serde_json::json!(TOOL_SETTINGS_VERSION)), vec![]),
                "defaultsVersion" => (Some(serde_json::json!(DEFAULTS_VERSION)), vec![]),
                record if cmd::prefscmds::CONFINED_FOLDERS.contains(&record) => (Some(serde_json::json!(ConfinedFolder::default())), vec![]),
                _ => Self::readable_entries(key, value).map_or((None, vec![]), |(kept, left_out)| (Some(kept), left_out)),
            };
            unread.push(UnreadPreference { key: key.clone(), entries });
            let Some(instead) = instead else { return false };
            *value = instead;
            true
        });
        (serde_json::from_value(Value::Object(read)).unwrap_or_default(), unread)
    }

    /// The preferences saved as `saved`, if each can hold its value. A group of options does not hold a
    /// list of its fields in order, nor a choice an object of one key, though both deserialize: they are
    /// saved as another kind of value. The entries of a list or a map are checked the same way. A number
    /// outside the preference's range ([`cmd::prefscmds::outside_range`]) is not held either.
    fn read_whole(saved: serde_json::Map<String, Value>) -> Option<Self> {
        if saved.iter().any(|(key, value)| cmd::prefscmds::outside_range(key, value)) {
            return None;
        }
        let other_kind =
            |saved: &Value, written: &Value| matches!((saved, written), (Value::Array(_), Value::Object(_)) | (Value::Object(_), Value::String(_)));
        let nested: Vec<(String, Value)> =
            saved.iter().filter(|(_, v)| v.is_array() || v.is_object()).map(|(key, v)| (key.clone(), v.clone())).collect();
        let prefs: Self = serde_json::from_value(Value::Object(saved)).ok()?;
        if nested.is_empty() {
            return Some(prefs);
        }
        let written = prefs.to_json();
        let holds = |(key, value): &(String, Value)| {
            let Some(own) = written.get(key) else { return true };
            let entries_hold = match (value, own) {
                (Value::Array(saved), Value::Array(own)) => !saved.iter().zip(own).any(|(s, o)| other_kind(s, o)),
                (Value::Object(saved), Value::Object(own)) => !saved.iter().any(|(k, s)| own.get(k).is_some_and(|o| other_kind(s, o))),
                _ => true,
            };
            entries_hold && !other_kind(value, own)
        };
        nested.iter().all(holds).then_some(prefs)
    }

    /// Whether the preference `key` can hold `value` ([`Self::read_whole`]).
    fn can_read(key: &str, value: Value) -> bool {
        Self::read_whole(serde_json::Map::from_iter([(key.to_string(), value)])).is_some()
    }

    /// The entries of `saved` that the preference `key` can hold, and the names of the others
    /// ([`UnreadPreference::entries`]). Returns `None` if `saved` isn't the kind of container
    /// `key` holds or if the remaining entries still can't be read. An empty container of the
    /// kind `key` holds returns `Some`.
    fn readable_entries(key: &str, saved: &Value) -> Option<(Value, Vec<String>)> {
        // Only an options group or a map can be an empty object, and neither holds a list's entries.
        let takes_object = Self::can_read(key, serde_json::json!({}));
        let mut left_out = vec![];
        let kept = match saved {
            Value::Array(list) if !takes_object => {
                let mut kept = vec![];
                for (i, entry) in list.iter().enumerate() {
                    if Self::can_read(key, serde_json::json!([entry])) {
                        kept.push(entry.clone());
                    } else {
                        let name = entry.get("name").and_then(Value::as_str).filter(|name| !name.is_empty());
                        left_out.push(name.map_or_else(|| format!("#{}", i + 1), str::to_string));
                    }
                }
                Value::Array(kept)
            }
            Value::Object(map) if takes_object => {
                let mut kept = map.clone();
                kept.retain(|name, entry| {
                    let read = Self::can_read(key, serde_json::json!({ (name.as_str()): entry }));
                    if !read {
                        left_out.push(name.clone());
                    }
                    read
                });
                Value::Object(kept)
            }
            _ => return None,
        };
        Self::can_read(key, kept.clone()).then_some((kept, left_out))
    }

    /// The rule of the Selection tool's box. A saved rule this version does not have means Touching.
    pub fn marquee_mode(&self) -> vectorcraft_tools::MarqueeMode {
        match self.marquee_selection.as_str() {
            "enclosed" => vectorcraft_tools::MarqueeMode::Enclosed,
            "directional" => vectorcraft_tools::MarqueeMode::Directional,
            _ => vectorcraft_tools::MarqueeMode::Touching,
        }
    }

    /// The screen checkerboard appearance for a document. Visibility is its own View setting.
    pub fn transparency_grid_appearance(&self, setup: &DocSetup) -> (GridSize, [Color; 2]) {
        if self.transparency_grid_override {
            (self.transparency_grid_size, Self::transparency_grid_colors([&self.transparency_grid_color1, &self.transparency_grid_color2]))
        } else {
            (setup.grid_size, setup.grid_colors)
        }
    }

    /// Read the preference colors for drawing, also when the saved settings contain a malformed color.
    pub fn transparency_grid_colors(colors: [&str; 2]) -> [Color; 2] {
        std::array::from_fn(|i| Color::from_hex(colors[i]).unwrap_or(GRID_COLOR_PRESETS[0].1[i]))
    }

    /// Update tool settings saved by an earlier version to [`TOOL_SETTINGS_VERSION`], once. Before
    /// version 1, leaving the Shape Builder saved its `pickColorFrom` whether or not it was
    /// changed, so a saved `artwork` becomes `swatches`. Without tool settings, nothing changes; a
    /// version newer than this one is kept.
    pub fn migrate_tool_settings(&mut self) {
        if self.tool_settings_version < 1
            && let Some(saved) = self.tool_settings.get_mut("shapeBuilder")
            && saved.get("pickColorFrom").and_then(Value::as_str) == Some("artwork")
        {
            saved.insert("pickColorFrom".into(), Value::from("swatches"));
        }
        self.mark_tool_settings_current();
    }

    /// Update preferences saved with an earlier version's defaults to [`DEFAULTS_VERSION`], once.
    /// Every preference is saved with its value, changed or not, so before version 1 a saved
    /// `smoothBitmaps` was the old default unless it was off: it becomes off. Before version 2 a
    /// saved `blackOnScreen` or `blackOutput` was the old default, `accurate`, unless it was
    /// `rich`: both become `rich`. Before version 3 a saved `addToolSubmenus` was the old default,
    /// off, unless it was on: it becomes on. A version newer than this one is kept.
    pub fn migrate_defaults(&mut self) {
        if self.defaults_version < 1 {
            self.smooth_bitmaps = false;
        }
        if self.defaults_version < 2 {
            self.black_on_screen = "rich".into();
            self.black_output = "rich".into();
        }
        if self.defaults_version < 3 {
            self.add_tool_submenus = true;
        }
        self.defaults_version = self.defaults_version.max(DEFAULTS_VERSION);
    }

    /// Record that [`Self::tool_settings`], when any is stored, is in this version's form.
    pub(crate) fn mark_tool_settings_current(&mut self) {
        if !self.tool_settings.is_empty() {
            self.tool_settings_version = self.tool_settings_version.max(TOOL_SETTINGS_VERSION);
        }
    }

    /// The `document.open` / place params `p` with `embeddedFonts: false` added when Preferences
    /// › File Handling › Use fonts embedded in imported PDFs is off and `p` gives no choice of its own.
    pub fn with_pdf_font_choice(&self, p: &serde_json::Value) -> serde_json::Value {
        if self.pdf_import_embedded_fonts || p.get("embeddedFonts").is_some_and(|v| !v.is_null()) {
            return p.clone();
        }
        let mut out = if p.is_object() { p.clone() } else { serde_json::json!({}) };
        out["embeddedFonts"] = serde_json::json!(false);
        out
    }

    /// Supplies missing file import preferences while keeping explicit command params.
    pub fn with_open_import_choices(&self, p: &serde_json::Value) -> serde_json::Value {
        let mut out = self.with_pdf_font_choice(p);
        if self.svg_import_standard_sizing && out.get("svgSizing").is_none_or(serde_json::Value::is_null) {
            if !out.is_object() {
                out = serde_json::json!({});
            }
            out["svgSizing"] = serde_json::json!("standard");
        }
        if self.load_document_fonts && out.get("loadDocumentFonts").is_none_or(serde_json::Value::is_null) {
            if !out.is_object() {
                out = serde_json::json!({});
            }
            out["loadDocumentFonts"] = serde_json::json!(true);
        }
        out
    }

    /// The Hold Shortcut Delay in seconds, inside its range. Reading a settings file keeps a number
    /// outside the range ([`cmd::prefscmds::outside_range`]), so it is brought inside here, and one
    /// that is not a number gives the default.
    pub fn key_hold_delay(&self) -> f64 {
        let (min, max) = KEY_HOLD_DELAY_RANGE;
        if self.key_hold_delay.is_finite() { self.key_hold_delay.clamp(min, max) } else { KEY_HOLD_DELAY }
    }
}

impl Default for Prefs {
    fn default() -> Self {
        let s = |v: &str| v.to_string();
        Self {
            keyboard_increment: 1.0,
            constrain_angle: 0.0,
            corner_radius: 12.0,
            disable_auto_add_delete: false,
            interpolate_control_points: false,
            delete_keeps_paths_joined: false,
            double_click_adds_anchor_points: false,
            ease_arc_ends: false,
            keep_ellipse_anchors_live: false,
            paintbrush_click_draws_dot: false,
            repeat_options_on_make: false,
            repeater_last_settings: false,
            repeater_resize_changes_count: false,
            repeater_create_mode: s("largest"),
            use_precise_cursors: false,
            show_tool_tips: true,
            show_tool_cards: false,
            search_finds_settings: false,
            show_external_script_warning: true,
            run_startup_scripts: false,
            anti_aliased_artwork: true,
            show_contour_gradient: false,
            select_same_tint_percent: false,
            show_home_screen: true,
            action_studio_auto_record: false,
            new_document_clipboard_preset: false,
            use_preview_bounds: false,
            transform_key_object_each: false,
            align_optical_centers: false,
            align_outside_edges: false,
            align_push_together: false,
            align_glyph_bounds_point: false,
            align_glyph_bounds_area: false,
            type_glyph_bounds: false,
            fade_region_outside_artboard: true,
            artboard_update_while_dragging: true,
            convert_to_artboards_offset: 0.0,
            artboards_panel_selects_tool: false,
            transparency_grid_by_default: false,
            transparency_grid_override: false,
            transparency_grid_size: GridSize::default(),
            transparency_grid_color1: GRID_COLOR_PRESETS[0].1[0].to_hex(),
            transparency_grid_color2: GRID_COLOR_PRESETS[0].1[1].to_hex(),
            display_print_size: true,
            double_click_to_isolate: true,
            show_clipped_art_in_isolation: false,
            isolate_active_layer_when_nothing_selected: false,
            ungroup_keeps_clipping_masks: false,
            transform_pattern_tiles: false,
            scale_corners: false,
            scale_strokes: false,
            scale_symbol_art_strokes: false,
            trim_inner_stroke_lobes: false,
            transform_again_follows_history: false,
            wireframes_trace_strokes_as_lines: false,
            zoom_with_mouse_wheel: false,
            ctrl_wheel_scrolls_sideways: true,
            alt_selects_menu_bar: false,
            scrub_numeric_fields: true,
            whole_ink_percents: false,
            show_selection_count_in_control_bar: false,
            trackpad_rotate_view: true,
            rotated_view_cross_guide: false,
            pan_with_space_without_click: false,
            hold_tool_keys: true,
            hold_shortcuts: false,
            key_hold_delay: KEY_HOLD_DELAY,
            escape_deselects: false,
            bounding_box_while_moving_and_drawing: false,
            bounding_box_stays_square: false,
            radial_repeat_center_handle: false,
            repeater_release_selects_shapes: false,
            paste_offset: 10.0,
            selection_tolerance: 3.0,
            marquee_selection: "touching".into(),
            object_selection_by_path_only: false,
            select_blends_and_envelopes_by_art: false,
            select_inside_unfilled_shapes: false,
            select_newly_drawn_objects: true,
            scissors_cut_width_profile: false,
            select_width_edited_paths: false,
            width_tool_start_arrow: false,
            highlight_similar_objects: true,
            snap_to_point_tolerance: 2.0,
            ctrl_click_selects_behind: true,
            keep_drawing_tool_during_selection_hold: false,
            zoom_to_selection: true,
            arrow_keys_nudge_after_layers_click: false,
            move_locked_with_artboard: false,
            reshape_keeps_handle_angles: false,
            reshape_bends_near_pointer: false,
            cmd_drag_scales_handles: false,
            arrow_keys_move_handles: false,
            alt_drag_keeps_copy: false,
            reflect_drag_draws_axis: false,
            anchor_size: 3,
            handle_style: s("solid"),
            highlight_anchors_on_hover: true,
            highlight_nearest_scissors_cut: false,
            show_handles_multiple_anchors: false,
            hide_anchors_with_selection_and_shape_tools: true,
            mark_path_start: false,
            hide_corner_widget_above: 177.0,
            pen_rubber_band: true,
            curvature_rubber_band: true,
            type_size_increment: 2.0,
            tracking_increment: 20.0,
            baseline_shift_increment: 2.0,
            show_east_asian_options: false,
            show_indic_options: false,
            warichu_preview: false,
            type_selection_by_path_only: false,
            font_names_in_english: true,
            auto_size_area_type: false,
            keep_point_type_in_place: false,
            font_preview: true,
            font_samples_on_white: false,
            font_preview_size: s("medium"),
            recent_fonts_count: 10,
            missing_glyph_protection: true,
            highlight_alternate_glyphs: false,
            show_character_alternates: true,
            highlight_substituted_fonts: true,
            invert_text_selection: false,
            placeholder_text: true,
            typed_lists: true,
            units_general: s("points"),
            units_stroke: s("points"),
            units_type: s("points"),
            units_asian_type: s("points"),
            numbers_without_units_are_points: true,
            transform_unit_steps: false,
            size_unit_menu: false,
            dimension_options_per_document: false,
            identify_objects_by: s("objectName"),
            guide_color: s("#4affff"),
            guide_style: s("lines"),
            lock_guides_by_default: false,
            cmd_ruler_drag_artboard_guides: false,
            grid_color: s("#c8c8c8"),
            grid_style: s("lines"),
            gridline_every: 72.0,
            grid_subdivisions: 8,
            grids_in_back: true,
            show_pixel_grid: true,
            smart_guide_color: s("#ff3dfc"),
            alignment_guides: true,
            object_highlighting: true,
            transform_tools_guides: true,
            construction_guides: true,
            construction_angles: s(vectorcraft_tools::guides::DEFAULT_CONSTRUCTION_ANGLES),
            type_path_angle_ticks: false,
            anchor_path_labels: true,
            measurement_labels: true,
            measure_curve_normals: false,
            measure_curve_normal_divisions: vectorcraft_tools::addons::measure_inspect::DIVISIONS,
            spacing_guides: true,
            drawing_spacing_guides: false,
            distance_guides: true,
            rotation_angle_ticks: false,
            rotation_ctrl_axis_lock: false,
            rotation_tick_step: rotation_step::DEFAULT_TICK,
            rotation_shift_step: rotation_step::DEFAULT_SHIFT,
            rotation_level_guides: false,
            snap_to_last_location: false,
            snap_moved_nearest: true,
            snap_moved_tangent: true,
            snap_active_artboard_only: false,
            snap_isolated_group_only: false,
            snap_keyboard_nudges_to_grid: false,
            allow_snapping: true,
            snap_to_size_reference: false,
            snap_to_slices: false,
            force_snap_to_grid: true,
            prefer_snap_targets_over_grid: false,
            snapping_tolerance: 4.0,
            snap_tangent: true,
            snap_perpendicular: true,
            show_slice_numbers: true,
            slice_line_color: s("#ff3f3f"),
            hyphenation_language: s("en-US"),
            hyphenation_exceptions: String::new(),
            fonts_folder: String::new(),
            fonts_folder_confined: None,
            load_document_fonts: false,
            plugins_folder: String::new(),
            plugins_folder_confined: None,
            plugin_zip_archives: false,
            plugin_instruction_budget: PluginBudget::Normal,
            scratch_primary: s("Startup"),
            scratch_secondary: s("None"),
            ui_brightness: s("mediumDark"),
            ui_accent: s("coral"),
            ui_color_scheme: s("classic"),
            ui_contrast: s("standard"),
            panel_dividers: s("gray"),
            underline_panel_labels: true,
            canvas_color: s("matchUi"),
            show_artboard_shadows: true,
            auto_collapse_icon_panels: false,
            task_bar_paint_popover: false,
            hide_status_bar_snapping: false,
            show_status_bar_timings: false,
            hide_properties_snap_options: false,
            swatch_group_folders: false,
            tool_group_labels: false,
            tool_strips_in_row: false,
            add_tool_submenus: true,
            ui_tool_icons: s("classic"),
            tool_icon_size: s("regular"),
            open_documents_as_tabs: true,
            large_tabs: false,
            compact_tabs: false,
            regular_width_tab_titles: false,
            menu_toggle_checkmarks: false,
            window_panels_in_one_list: false,
            ui_scaling: 1.0,
            scale_cursor_with_ui: false,
            isolation_dim_opacity: 50.0,
            interface_language: s("auto"),
            ui_direction: s("language"),
            system_title_bar: false,
            app_title_bar: false,
            gpu_performance: true,
            animated_zoom: true,
            gpu_preference: s("automatic"),
            low_latency_drawing: false,
            history_states: 500,
            real_time_drawing: true,
            render_threads: -1,
            linux_display_server: s("automatic"),
            monitor_profile_display: true,
            background_save: true,
            background_export: true,
            export_as_raster_options: false,
            export_for_screens_extended: false,
            export_selection_per_object: false,
            warn_type_over_artboard_edge: false,
            autosave_recovery: true,
            autosave_interval: 2,
            recovery_folder: String::new(),
            recovery_off_for_complex: false,
            save_to_file_automatically: false,
            save_to_file_interval: 5,
            recent_files_count: 20,
            low_res_proxy_eps: false,
            pdf_import_embedded_fonts: true,
            svg_import_standard_sizing: false,
            anti_aliased_bitmaps: false,
            smooth_bitmaps: false,
            update_links: s("askWhenModified"),
            pdf_text_as: s("text"),
            pdf_text_as_for_ai: false,
            copy_as_svg: true,
            copy_as_pdf: true,
            copy_aicb: false,
            aicb_mode: s("preserveAppearance"),
            paste_text_formatting: s("keep"),
            black_on_screen: s("rich"),
            black_output: s("rich"),
            touch_workspace: true,
            touch_gestures: true,
            override_char_color: true,
            pattern_tile_edge_color: {
                let [r, g, b] = vectorcraft_doc::LAYER_COLORS[0].1;
                Color::rgb8(r, g, b).to_hex()
            },
            eyedropper: Default::default(),
            pathfinder: Default::default(),
            glyph_snap: Default::default(),
            pixel_snap: Default::default(),
            flattener_presets: vec![],
            trace_presets: vec![],
            gradient_presets: vec![],
            width_profiles: vec![],
            width_profile_order: vec![],
            japanese_crop_marks: false,
            new_art_basic: true,
            color_themes: vec![],
            new_doc_presets: vec![],
            recent_new_docs: vec![],
            pdf_presets: vec![],
            screen_export_presets: vec![],
            templates_folder: String::new(),
            edit_original_system_defaults: true,
            append_converted: true,
            use_compression: false,
            explorer_app_icon: false,
            host_save_in_place: false,
            web_export_presets: vec![],
            native_save_options: serde_json::Map::new(),
            web_export_settings: None,
            print_presets: vec![],
            repeater_presets: Default::default(),
            last_print_paper: serde_json::Map::new(),
            last_screen_export: serde_json::Map::new(),
            constrain_proportions: false,
            single_corner_radius: true,
            transform_panel_patterns: "default".to_string(),
            use_registration_point_for_symbol: false,
            show_on_shape_creation: false,
            tool_settings: Default::default(),
            tool_settings_version: 0,
            defaults_version: DEFAULTS_VERSION,
            perspective_presets: vec![],
            guide_grid_presets: vec![],
            blend_options: None,
            perspective_widget: Default::default(),
            import_matches: vec![],
            script_preferences: Default::default(),
        }
    }
}
