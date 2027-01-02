use super::{NodeId, Value, cmd, find_command};

/// The commands that act on the active artboard (#693), which the app passes as their `artboard`:
/// Paste in Place, in Front and in Back paste onto it, Align to Artboard aligns to it, Distribute
/// Objects and Distribute Spacing with Align to Artboard distribute objects across it, All on
/// Active Artboard selects on it, and Edit Symbol from the Symbols panel centers the symbol's art
/// on it, Add Artboard Guides puts its guide around it, and Guide Grid makes its guides on it. A
/// `command.batch` given `artboard` passes it on to each of their steps that names none.
pub const ON_ACTIVE_ARTBOARD: [&str; 12] = [
    "addon.arrange.artboardGuides",
    "edit.copy",
    "edit.cut",
    "edit.pasteInPlace",
    "edit.pasteInFront",
    "edit.pasteInBack",
    "guide.grid",
    "object.align",
    "object.distribute",
    "object.distributeSpacing",
    "select.allOnArtboard",
    "symbol.edit",
];

/// The commands that resize the artboards the app passes (Object › Artboards): the app passes the
/// selected artboards to Fit to Artwork Bounds as its `indices`, and the active artboard to Fit to
/// Selected Art as its `index`. A `command.batch` given `artboard` passes it on, as `index`, to
/// each of their steps that names none; a Fit to Artwork Bounds step that names neither `index` nor
/// `indices`, while the Artboard tool is chosen with several artboards selected, gets those as its
/// `indices` instead.
pub const FIT_ACTIVE_ARTBOARD: [&str; 2] = ["artboard.fitToArt", "artboard.fitToSelection"];

/// The commands that the Rectangle, Rounded Rectangle, Ellipse, Polygon, Star and Line Segment
/// tools and their dialogs, and the Shaper tool for a shape it recognizes, run to draw a shape
/// ([`crate::Session::take_shape_drawn`]).
pub const DRAWS_SHAPE: [&str; 5] = ["shape.rectangle", "shape.ellipse", "shape.polygon", "shape.star", "shape.line"];

/// Drawing commands for Arc, Three-Point Arc, Spiral, Rectangular Grid, Polar Grid, Flare, Pencil,
/// Paintbrush, Blob Brush, Smart Connector and their drawing dialogs. They also cover the Circle
/// Tool, the Tangent Circle Tool and its radius dialog, the Curvature Circle Tool, the Ellipse
/// tool's three Shift-clicks, and the tools of plug-ins. Like [`DRAWS_SHAPE`], these commands take
/// `select: false` to restore the prior selection in the same undo step. Quick Pen, Smart Pen,
/// Parametric Shape, 3D Box and the graph tools still select what they draw when Select Newly Drawn
/// Objects is off.
pub const DRAWS_NEW_ART: [&str; 13] = [
    "shape.arc",
    "shape.threePointArc",
    "shape.spiral",
    "shape.rectangularGrid",
    "shape.polarGrid",
    "shape.flare",
    "path.freehand",
    "brush.freehand",
    "path.blob",
    "connector.create",
    "shape.circleThroughPoints",
    "shape.curvatureCircle",
    vectorcraft_tools::plugin_tool::COMMAND,
];

/// `(command, param)` pairs the journal records only so a replay reproduces the original run
/// (dates from the clock: `cmd::clock_date`; the artboards the app passes to the
/// [`ON_ACTIVE_ARTBOARD`] and [`FIT_ACTIVE_ARTBOARD`] commands and to a batch; the artboards the
/// Artboard tool had selected for its commands and for Paste in Place, in Front and in Back; the artboards and art Cut and Copy took with that
/// tool chosen; the matched artwork an Artboard tool drag carried; the view's center the app
/// passes to Edit Symbol; the source box inferred by Free Distort; the characters the Type tool had
/// selected for Change Case or a library's Place Inline; the open drawings a font collection export or the begin of an undo group in a batch lists by index; the
/// neighbors' anchors and curves the Shared Points tool moved and bent with the selected ones; whether
/// a batch plays on in an action; and the flag that keeps a screen export from writing a second time), and the library New Swatch also added to,
/// which a replay passes over; an action leaves them out ([`Session::journal_for_action`]).
const REPLAY_ONLY: [(&str, &str); 59] = [
    ("edit.undoGroup.begin", "documents"),
    ("command.batch", crate::cmd::fileio::CONTINUES_ACTION),
    ("object.nudge", "with"),
    ("path.moveAnchors", "with"),
    ("action.batch", crate::cmd::fileio::REMEMBERS_EACH_PAINT),
    ("action.batch", "resolvedBatchSteps"),
    ("command.batch", crate::cmd::fileio::REMEMBERS_EACH_PAINT),
    ("command.batch", crate::cmd::fileio::REPEAT_COMMITTED_TRANSFORM),
    ("edit.copy", "artboard"),
    ("edit.cut", "artboard"),
    ("file.new", "created"),
    ("addon.arrange.artboardGuides", "artboard"),
    ("guide.grid", "artboard"),
    ("edit.newDocumentFromState", "created"),
    ("document.save", "modified"),
    ("file.saveAs", "modified"),
    ("edit.pasteInPlace", "artboard"),
    ("edit.pasteInFront", "artboard"),
    ("edit.pasteInBack", "artboard"),
    ("edit.pasteInPlace", "artboards"),
    ("edit.pasteInFront", "artboards"),
    ("edit.pasteInBack", "artboards"),
    ("object.align", "artboard"),
    ("object.distribute", "artboard"),
    ("object.distributeSpacing", "artboard"),
    ("object.distort", "resolvedFrom"),
    ("artboard.fitToArt", "index"),
    ("artboard.fitToArt", "indices"),
    ("artboard.fitToSelection", "index"),
    ("artboard.duplicate", "selectedArtboards"),
    ("artboard.copy", "selectedArtboards"),
    ("artboard.cut", "selectedArtboards"),
    ("artboard.rename", "selectedArtboards"),
    ("artboard.switchOrientation", "selectedArtboards"),
    ("artboard.align", "selectedArtboards"),
    ("artboard.align", "activeArtboard"),
    ("artboard.distribute", "selectedArtboards"),
    ("artboard.distribute", "activeArtboard"),
    ("artboard.distributeSpacing", "selectedArtboards"),
    ("artboard.distributeSpacing", "activeArtboard"),
    ("addon.type.fontSheet", "activeArtboard"),
    ("addon.document.floodFillArtboards", "activeArtboard"),
    ("addon.color.screenMarks", "activeArtboard"),
    ("edit.copy", "selectedArtboards"),
    ("edit.copy", "art"),
    ("edit.cut", "selectedArtboards"),
    ("edit.cut", "art"),
    ("select.allOnArtboard", "artboard"),
    ("symbol.edit", "artboard"),
    ("symbol.edit", "viewCenter"),
    ("command.batch", "artboard"),
    ("artboard.move", "matchedArt"),
    ("type.changeCase", "selectedText"),
    ("text.setRangeStyle", "selectedText"),
    ("library.use", "selectedText"),
    ("document.exportFontCollection", "documents"),
    ("document.exportForScreens", crate::cmd::fileio::SCREEN_EXPORT_REMEMBER_ONLY),
    ("swatch.new", "addToLibrary"),
    ("swatch.new", "newLibrary"),
];

pub(crate) fn svg_source_unchanged(id: &str, result: &Value) -> bool {
    id == "document.editSvgSource" && result.get("changed").and_then(Value::as_u64) == Some(0)
}

/// Whether the undo group command `id`, which named an owner or asked about an open step, neither began nor ended a group nor
/// added a document to one, as its `result` says. Such a command is not journaled, also not as a step of a batch.
pub(crate) fn undo_group_unchanged(id: &str, result: &Value) -> bool {
    let reply = match id {
        "edit.undoGroup.begin" => "began",
        "edit.undoGroup.end" => "ended",
        _ => return false,
    };
    result.get(reply) == Some(&Value::Bool(false)) && result.get("added").is_none()
}

/// Whether command `id` ends the group that `edit.undoGroup.begin` began. Its journal entry, or its step in a batch, belongs
/// to no undo group: one that is still open afterwards was opened by something else, and a cancel of it keeps the end.
pub(crate) fn ends_undo_group(id: &str) -> bool {
    id == "edit.undoGroup.end"
}

/// `p`, the params of command `id` and those of a `command.batch`'s steps, without their [`REPLAY_ONLY`] values or batch step flags for files already written,
/// and those of an `action.batch`'s New Swatch steps without their library.
/// A `select.all` `editing` id becomes true: the action does not name the frame of this document.
/// References to art ([`crate::action_art::PICKED_ART`]) go with the ids they stand for.
pub(crate) fn strip_replay_only(id: &str, p: &mut Value) {
    let strip = |id: &str, p: &mut Value| {
        let referring = p.get(crate::action_art::PICKED_ART).is_some().then(|| p.clone());
        if let Value::Object(m) = p {
            if id == "document.editSvgSource" && m.contains_key("recorded") {
                m.retain(|key, _| key == "recorded");
                return;
            }
            m.retain(|k, _| !REPLAY_ONLY.iter().any(|&(c, key)| c == id && key == k));
            if id == "plugin.run" && m.contains_key("params") && m.get("useSelection").and_then(Value::as_bool) == Some(true) {
                m.remove(crate::cmd::plugin::RESOLVED_SELECTION_IDS);
            }
            if id == "select.all"
                && let Some(editing) = m.get_mut("editing")
                && !editing.is_null()
            {
                *editing = Value::Bool(true);
            }
        }
        if let Some(recorded) = referring {
            crate::action_art::drop_removed_references(p, &recorded);
        }
    };
    strip(id, p);
    // Batches don't nest: one level of steps.
    let Some(Value::Array(steps)) = p.get_mut("commands") else { return };
    // The app passes nothing to the steps of a Batch run: their artboards are the ones its caller
    // gave, and only the library of a New Swatch is left out.
    if id == "action.batch" {
        for step in steps.iter_mut().filter(|step| step["command"] == "swatch.new") {
            if let Some(Value::Object(p)) = step.get_mut("params") {
                p.retain(|key, _| !matches!(key.as_str(), "addToLibrary" | "newLibrary"));
            }
        }
    } else if id == "command.batch" {
        for step in steps {
            if let Some(step) = step.as_object_mut() {
                step.remove(crate::cmd::fileio::PREVIEW_OUTPUT_RECORDED);
            }
            let id = step.get("command").and_then(Value::as_str).unwrap_or_default().to_string();
            if let Some(p) = step.get_mut("params") {
                strip(&id, p);
            }
        }
    }
}

/// Queries that apply the edit the active tool is computing before they run, as edits do
/// ([`Session::finish_tool_edit`]): a batch runs edits, Find Objects and Find Art when
/// they select ([`only_finds`] is false), Select All Instances and Lock Guides change the selection, and the proof views, preferences and added fonts
/// can give the documents new revisions (they draw again, and type lays out again).
const WAIT_FOR_TOOL_EDIT: &[&str] = &[
    "document.exportFont",
    "document.exportFontSpecimen",
    "document.exportFontFeatures",
    "document.exportFontCollection",
    "document.installFont",
    "document.removeInstalledFont",
    "script.run",
    "command.batch",
    "actionStudio.play",
    "document.find",
    "art.find",
    "symbol.selectInstances",
    "view.guides.lock",
    "view.proofSetup",
    "view.proofSetup.load",
    "view.proofColors",
    "view.overprintPreview",
    "view.separationsPreview",
    "prefs.set",
    "prefs.reset",
    "prefs.import",
    "text.addFontFiles",
    "text.useDocumentFonts",
];

/// Does command `id`, run on its own, first apply the edit the active tool is computing on
/// another thread and the input held for it ([`Session::finish_tool_edit`])? Every command that
/// can edit, select, save or give a document a new revision does; queries that only read do not
/// (`every_command_with_junk_params` and `commands_that_do_not_wait_for_a_tool_edit_change_no_document`
/// in the command sweep check them). A frontend that adds params from
/// its own state (the active artboard) applies them first itself.
pub fn waits_for_tool_edit(id: &str) -> bool {
    find_command(id).is_some_and(|spec| spec.journal || WAIT_FOR_TOOL_EDIT.contains(&id))
}

/// Does command `id` change the fonts available or the Language packs and lay the type of the open documents out again
/// as it runs? A selected range of text can then be lost, and the reply may hold a warning about it.
pub fn refreshes_fonts(id: &str) -> bool {
    matches!(
        id,
        "text.rescanFonts"
            | "text.addFontFiles"
            | "text.useDocumentFonts"
            | "document.installFont"
            | "document.removeInstalledFont"
            | "proof.installPack"
            | "proof.removePack"
    )
}

/// Is command `id` a query that replaces the clipboard, or the copied Repeater geometry? A script's
/// or a plug-in run's end sets both, so these wait for it as edits do
/// ([`crate::Session::execute`]).
pub(crate) fn query_replaces_clipboard(id: &str) -> bool {
    id.starts_with("clipboard.import") || id == "object.repeater.geometry.copy"
}

/// Does command `id` first install the plug-ins still loading on other threads
/// ([`crate::Session::finish_plugin_loads`])? Plug-in commands do, a plug-in's own commands
/// included, and so does every command that waits for a tool edit ([`waits_for_tool_edit`]);
/// queries that only read, and view commands, go ahead while the plug-ins load.
pub fn waits_for_plugin_loads(id: &str) -> bool {
    (id.starts_with(vectorcraft_plugins::PREFIX) && id != "plugin.capabilities") || waits_for_tool_edit(id)
}

/// Journaled commands that go ahead while type is laid out without the installed fonts: they open,
/// close or show a document, and store nothing of how type is laid out. So do `select.…` and
/// `file.new…`, except `file.newProfiles.applyDefaults`, which edits the open document. A recovery
/// copy, which is also made at once when the window's graphics are lost, says that the fonts had not
/// been read, and is laid out again as it is restored.
const SKIPS_FONT_SCAN: &[&str] =
    &["document.open", "document.activate", "document.move", "file.close", "file.closeAll", "file.recovery.save", "app.toast"];

/// Queries that wait for the installed fonts: they run other commands, write what a document looks
/// like, or tell which fonts are missing. So do `clipboard.export…`, `clipboard.import…` (what they
/// read is pasted as it is) and [`writes_artwork`]'s. `css.selection`, `css.generate` and
/// `document.svgSource` do not: the panels that show them ask again when the type is laid out again.
const WAITS_FOR_FONT_SCAN: &[&str] = &[
    "command.batch",
    "cut.dryRun",
    "cut.preview",
    "document.auditFontOutlines",
    "document.compare",
    "document.installFont",
    "document.json",
    "document.preflight",
    "document.removeInstalledFont",
    "document.serialize",
    "object.repeater.geometry.copy",
    "print.preview",
    "script.palette.event",
    "script.run",
    "script.startup.run",
    "text.addFontFiles",
    "text.compareFonts",
    "text.documentFonts",
    "text.findFontFiles",
    "text.fonts",
    "text.missingFonts",
    "text.similarFonts",
    "text.useDocumentFonts",
    "type.retypeFonts",
    "type.retypeScan",
    "type.retypeSimilar",
    "webExport.optimizeToFileSize",
];

/// How the ids of the commands start that write, print or copy out the document, or open the dialog
/// that does, the app's own included.
const WRITES_ARTWORK: &[&str] = &[
    "assets.export",
    "css.copy",
    "css.export",
    "cut.export",
    "docInfo.save",
    "document.export",
    "document.save",
    "file.export",
    "file.package",
    "file.print",
    "file.save",
    "file.showPackage",
    "ui.collectForExport",
    "ui.cssProperties.copySelected",
    "ui.cutDialog",
    "ui.cutDryRun",
    "ui.packageDialog",
    "ui.savePdfDialog",
];

/// Does command `id`, the engine's or the app's own, write, print or copy out the document, or open
/// the dialog that does? The app lays type out in the installed fonts first
/// ([`crate::Session::finish_fonts`]). The export presets and settings, which panels read, hold no
/// artwork.
pub fn writes_artwork(id: &str) -> bool {
    WRITES_ARTWORK.iter().any(|start| id.starts_with(start)) && !id.starts_with("document.exportPresets") && id != "document.exportSettings"
}

/// Queries, beside [`writes_artwork`]'s, whose reply holds or draws the document as it is laid out.
const READS_LAYOUT: &[&str] = &[
    "cut.dryRun",
    "cut.preview",
    "document.compare",
    "document.json",
    "document.preflight",
    "document.serialize",
    "print.preview",
    "webExport.optimizeToFileSize",
];

/// Does engine command `id` write out, hold or draw the document as it is laid out without editing its
/// art, so that it can read a copy laid out in the fonts now ([`crate::Session::with_layout_now`])? A
/// save lays out the copy it writes itself, since it marks the open document as saved.
pub(crate) fn reads_layout(id: &str) -> bool {
    READS_LAYOUT.contains(&id) || (writes_artwork(id) && !["document.save", "file.save"].iter().any(|save| id.starts_with(save)))
}

/// Does engine command `id` wait for the installed fonts' first scan when type has been laid out
/// without them ([`crate::Session::awaits_fonts`])? Every command that can edit, save, export or
/// print does; queries that only read, selecting, and opening and closing documents do not.
pub fn waits_for_fonts(id: &str) -> bool {
    find_command(id).is_some_and(|spec| {
        if spec.journal {
            !(SKIPS_FONT_SCAN.contains(&id) || id.starts_with("select.") || (id.starts_with("file.new") && id != "file.newProfiles.applyDefaults"))
        } else {
            WAITS_FOR_FONT_SCAN.contains(&id)
                || ["clipboard.export", "clipboard.import"].iter().any(|start| id.starts_with(start))
                || writes_artwork(id)
        }
    })
}

/// Journaled commands that write a file and change nothing in the document: with an object of a
/// dynamic symbol instance's art selected, they read the instance as queries do
/// ([`crate::Session::execute`]).
pub(crate) const JOURNALED_READS: &[&str] = &["css.export"];

/// Queries that find objects and, with some params ([`find_selects`]), select what they find.
const FINDS: &[&str] = &["document.find", "art.find"];

/// Is `id` with `params` a find that leaves the selection as it is, or a question whether a step is open
/// ([`asks_about_a_step`])? It goes ahead as the
/// queries that only read do, although [`waits_for_tool_edit`] and [`waits_for_plugin_loads`] name the command.
pub fn only_finds(id: &str, params: &Value) -> bool {
    (FINDS.contains(&id) && !find_selects(id, params)) || asks_about_a_step(id, params)
}

/// Is `id` with `params` an `edit.undoGroup.begin` that only asks whether a group or step is open (`joined`)? It begins
/// nothing and changes nothing.
pub(crate) fn asks_about_a_step(id: &str, params: &Value) -> bool {
    id == "edit.undoGroup.begin" && params.get("joined").is_some_and(|joined| !joined.is_null())
}

/// Does the query `id` select what it finds with `params`? It is then journaled, waits for the runs that hold the
/// documents and is recorded as a step of an action, as a command that selects is.
pub fn find_selects(id: &str, params: &Value) -> bool {
    match id {
        "document.find" => params.get("select").and_then(Value::as_bool) == Some(true),
        "art.find" => params.get("mode").and_then(Value::as_str).is_some_and(|mode| mode != "preview"),
        _ => false,
    }
}

const JOURNALED_FILE_QUERIES: &[&str] =
    &["document.exportFont", "document.exportFontSpecimen", "document.exportFontFeatures", "document.exportFontCollection"];

/// Whether this query writes a file and journals the successful write. With no path, a font
/// export reads the preview on show and returns the bytes.
pub fn journaled_file_query(id: &str, params: &Value) -> bool {
    JOURNALED_FILE_QUERIES.contains(&id) && params.get("path").and_then(Value::as_str).is_some_and(|path| !path.trim().is_empty())
}

/// Commands that act on the selection and take `ids` by selecting them first (`select.set`, with
/// its checks), then running as on the selection: the result and the selection afterwards are the
/// menu command's (#2130).
pub(crate) const SELECTS_GIVEN_IDS: &[&str] = &[
    "edit.duplicate",
    "object.arrange.bringForward",
    "object.arrange.bringToFront",
    "object.arrange.sendBackward",
    "object.arrange.sendToBack",
    "object.arrange.sendToCurrentLayer",
    "object.clippingMask.make",
    "object.clippingMask.release",
    "object.compoundPath.make",
    "object.compoundPath.release",
    "object.compoundShape.expand",
    "object.compoundShape.make",
    "object.compoundShape.release",
    "object.compoundShape.setMode",
    "object.group",
    "object.hide",
    "object.lock",
    "object.move",
    "object.pathfinder.crop",
    "object.pathfinder.divide",
    "object.pathfinder.exclude",
    "object.pathfinder.intersect",
    "object.pathfinder.merge",
    "object.pathfinder.minusBack",
    "object.pathfinder.minusFront",
    "object.pathfinder.outline",
    "object.pathfinder.trap",
    "object.pathfinder.trim",
    "object.pathfinder.unite",
    "object.reflect",
    "object.rotate",
    "object.scale",
    "object.setLength",
    "object.shear",
    "object.ungroup",
];

/// Commands whose `ids` (or `id`) may name ruler guide nodes as well as objects: the Layers panel's
/// eye and lock on a guide's row, and a drag down either column that passes guide rows. Every other
/// command given a ruler guide's id refuses it (the guide commands take guides by index).
pub(crate) const TAKES_GUIDE_IDS: &[&str] = &["layer.setProps"];

/// The non-empty `ids` given to a command whose params description names `ids` as a key (the
/// key callers outside the app may pass it, [`cmd::params::takes_key`]), or its `id` as `ids` of
/// one when no `ids` are given and the description takes `id` so
/// ([`cmd::params::id_stands_for_ids`]), as [`cmd::targets`] reads them. Entries of `ids` that are
/// not ids are left out of this list; `Session::execute` refuses them before it reads it.
pub(crate) fn given_ids(description: &'static str, params: &Value) -> Option<Vec<NodeId>> {
    if !cmd::params::takes_key(description, "ids") {
        return None;
    }
    match params.get("ids").filter(|v| !v.is_null()) {
        Some(v) => v.as_array().map(|a| a.iter().filter_map(Value::as_u64).map(NodeId).collect()),
        None => cmd::id_param(params, "id").filter(|_| cmd::params::id_stands_for_ids(description)).map(|id| vec![id]),
    }
    .filter(|ids| !ids.is_empty())
}
