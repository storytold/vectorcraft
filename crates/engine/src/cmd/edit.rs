//! File (document-level) and Edit commands, plus document queries.

use crate::interaction::{ExplicitUndoGroup, new_step_id};
use crate::swatch_state::Delivery;
pub(super) use vectorcraft_flatten::placed::pasted_frame_ids;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{ChangedMasks, Document, IdMap, IdSet, Node, NodeId, NodeKind, RulerMode, Selection, SymbolBoxes, TransformedMasks, Unit};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};
use vectorcraft_tools::meshedit::EditPoints;

use super::clipboard::SwatchChoices;
use super::object::{GridMoves, grid_moves};
use super::{
    CommandSpec, Result, Session, always, bad, can_clear_history, can_redo, can_undo, check_numbers, checked_ids_param, clock_date, cmd, date_param,
    f64_req, finite_numbers, has_clipboard, has_doc, has_selection, has_selection_guides_or_artboard_tool, has_selection_or_guides, index, number_or,
    object_param, ok, optional_point, str_param, switch_or, u64_req,
};
use crate::session::EditValidation;
use crate::{Clipboard, DocState, EngineError, SourceLayer, inspect};

/// Register editing commands, including document-to-document artwork drops and their parameter contracts.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "file.new",
            "New…",
            ["File"],
            None,
            "{preset?: a name from file.newPresets (start from it; the other params change it), presetCategory?: a category of file.newPresets (preset names a preset of that category; default: a saved preset first, then the built-in ones; an unknown category, or one without preset, is an error), name?|title?: document name (default Untitled-N), width?: pt=612|\"210 mm\", height?: pt=792 (each more than 0 and at most 3,999,856 pt, as artboard.new takes them), units?: \"Pixels\"|\"Points\"|\"Picas\"|\"Inches\"|\"Millimeters\"|\"Centimeters\"|\"Feet\"|\"Yards\"|\"Meters\"|\"Feet & Inches\" (default: prefs unitsGeneral, as print presets; screen presets: Pixels), orientation?: \"portrait\"|\"landscape\" (swaps width and height to match), artboards?: n (a whole number, 1–1000), artboardLayout?: {layout?: \"gridByRow\"|\"gridByColumn\"|\"row\"|\"column\", columns?: n (a whole number, 1–1000; default: all in one row), rows?: n (a whole number, 1–1000; gridByColumn only, an error with another layout: that many rows, in place of columns; a preset keeps them until columns without rows or another layout is given), spacing?: pt=20, rightToLeft?: bool}, bleed?: pt|[top, bottom, left, right]|{top?, …} (0–72 pt), backgroundContents?: \"transparent\"|\"white\" (a white artboard background, not an object), colorMode?: \"rgb\"|\"cmyk\" (a CMYK document starts with CMYK swatches, stores applied colors as CMYK, and has a shipped Default Graphic Style with a CMYK white fill and a 1 pt process black stroke), canvas?: \"standard\"|\"infinite\" (default: the preset's canvas, or standard without a preset; any other value is an error; an infinite canvas holds art up to 1,000,000,000 pt from the origin instead of 4,000,000 pt and zooms from 0.0001% to 10,000,000% instead of 3.13% to 64,000%; it keeps its artboards, whose sizes have the same limits; files of version 6 and later hold it; document.setup changes it later), rasterEffectsPpi?: 72|150|300 (1–2400), previewMode?: \"default\"|\"pixel\"|\"overprint\" (overprint turns Overprint Preview on, pixel Pixel Preview in the app; default leaves both), alignNewObjectsToPixelGrid?: bool (Advanced Options › Align New Objects to Pixel Grid: paths drawn in the document are pixel-aligned; default on for the Mobile and Web presets, else off; document.setup changes it later), profile?: a category of file.newPresets|null (the New Document profile the document starts from, see file.newProfiles; default: a built-in preset's category, kept by the saved and Recent presets made from it; null or no preset: the defaults; inks of a file its art links to that are converted to RGB, such as those of a CMYK image with transparency, go through the CMYK profile that file embeds when it is usable, else through the new document's CMYK space, with the black point compensation of Color Settings both times (the profile of a JPEG 2000 file is used without it)), created?: Unix seconds|null (File Info's created date; default now, recorded in the journal so a replay matches), size?: a preset's size label (a preset file.newPresets lists can be passed back; ignored)} → {index, previewMode, profile?: the profile applied, warnings?: [text] (a color profile the profile's file carries that can't be used), profileError?: {profile, reason} (its file is a link or a folder, could not be read, was larger than 64 MiB or is not a native document, or the request may not read the profiles folder, a reason that leaves out the folder's path: the document has the defaults)}; new art starts with the new document's Default Graphic Style, as after paint.default, whatever fill, stroke, style, effects or transparency were set before; the size is remembered in file.newPresets' Recent",
            always,
            super::newdoc::file_new
        ),
        cmd!("file.close", "Close", ["File"], Some("Cmd+W"), "{index?}", has_doc, file_close),
        cmd!(
            query "document.list",
            "List Open Documents",
            [],
            None,
            "{} → {documents: [{index, title, dirty}], activeIndex: index or null}: open documents in tab order, with the zero-based indices document.activate takes, their displayed tab titles (not paths), and whether they have unsaved changes; does not activate or modify documents",
            always,
            doc_list
        ),
        cmd!("document.activate", "Activate Document", [], None, "{index}", always, doc_activate),
        cmd!(
            "document.move",
            "Move Document",
            [],
            None,
            "{from?: index (default: the current document), to: index (0 = the first tab; past the last document = the last tab)} → {index}: moves the document to tab `to`, as dragging its tab along the tab strip does; the documents between shift by one, the order Window › Next/Previous Document steps through follows, and the current document stays the current one",
            has_doc,
            doc_move
        ),
        cmd!(
            "document.setSaved",
            "Set Saved State",
            [],
            None,
            "{index?: the document (default: the current one), saved: true or false} records the document as saved (true: Close asks nothing until the next edit) or as having unsaved changes (false), without saving it or adding an undo step; a document already in that state is left as it is",
            has_doc,
            doc_set_saved
        ),
        cmd!(query "document.inspect", "Inspect Document", [], None, "{depth?, childLimit?, ids?: [id…] (list just these nodes, of any level, in this order, under `nodes` in place of `layers`; an unknown id is an error; at most 10000), kind?: panel label such as Layer; Group; Path; Type or Image (exact, ignoring case; list every such node under `nodes`, each with `path`, its ancestor ids with the layer first, searching the subtrees of `ids` when given), limit?: at most this many entries of the list, offset?: entries skipped first (default 0; with `ids`, `kind`, `limit` or `offset` the reply adds `total`, the entries before paging)} → path (the document's file; null when automation read roots are in force and the file is outside them), layer tree (each node: id, name, kind, visible, locked, bounds, opacity (0–1) and opacityPct (0–100 %, the scale object.setProps takes) when below 1, blend when not Normal, fill, stroke and strokeWidth of objects and compound paths; a compound path's members have compoundMember: true instead of paint, which is the compound's; text with Ruby readings omitted by layout reports `rubyOmitted: true`), artboards, selection, history (a sliced tree reports childCount); without the scope options the reply is the whole layer tree", has_doc, doc_inspect),
        cmd!(query "document.node", "Inspect Object", [], None, "{id, summary?: compact summary, depth?: child levels in the summary (default all), childLimit?: children shown per node (default all; a level that shows fewer reports childCount)} → one object", has_doc, doc_node),
        cmd!(query "document.find", "Find Objects", [], None, "{name?: substring of the Layers panel name, kind?: panel label such as Group; Path; Type or Image (exact), text?: substring of type content, within?: [x, y, width, height] (an object's geometric bounds inside this rectangle, edges included; document points as document.inspect's bounds; layers never match this or the size filters), intersects?: [x, y, width, height] (bounds touching or overlapping it), minWidth?, maxWidth?, minHeight?, maxHeight?: pt (the bounds' size), minThickness?, maxThickness?: pt (the smaller of the bounds' width and height), minArea?, maxArea?: pt² (the bounds' width × height), minAnchors?, maxAnchors?: anchor points of a path (a compound path's members together; other objects never match), select?: bool (also select the matches, leaving out hidden and locked ones, those inside another match, and a compound path's members unless the compound path is isolated; Select > Reselect repeats it), limit?: max matches listed (default 100, 0 counts only)} → {matches: [{id, name, kind, path}], total, selected (with select: the count selected)}; at least one filter, all of them matching", has_doc, doc_find),
        cmd!(
            query "document.compare",
            "Compare with Image",
            [],
            None,
            "{path: an image file (PNG, JPEG, WebP, TIFF or BMP), artboard?: index=0, background?: \"#rrggbb\"=\"#ffffff\" (the render and the image are both flattened on it), threshold?: 0.08 (0–1), diffPath?: a PNG to write (each pixel's absolute R, G and B differences)} render the artboard at the image's size (the image's width in pixels over the artboard's width in points), drawn as document.export draws a PNG (linked images and placed documents from their files, the artboard's background color behind its art, without the temporary layer of symbol or opacity mask editing, pure CMYK black as the blackOutput preference sets it), and compare it with the image; an image whose height differs by more than a pixel from the artboard's height at that scale is refused (not in the browser) → {width, height, rmse: the root mean square of the R, G and B differences, 0–1 (6 decimals), over: the pixels with a channel that differs by more than threshold, total: the pixels, threshold, diffPath?, warnings?: as a PNG export's (type that doesn't fit its frame, an image that couldn't be decoded, type in a font or style that isn't available, previews drawn because a linked file can't be read)}",
            has_doc,
            doc_compare
        ),
        cmd!(query "document.json", "Document JSON", [], None, "{} → complete document model (with automation read roots, a linked or placed file outside them is named by its file name alone, without its relative path, size or date, in brush art too, and so are a data set's image value and a linked JavaScript file in svg_scripts outside them (a URL is kept); a relative path that leads outside them is left out; a stored brush entry that does not read as a brush is left out; a folder outside them is left out of export_settings)", has_doc, |s, _| {
            let st = s.doc()?;
            let mut d = super::links::with_hidden_paths_named(&st.doc, super::links::LinkBase::of(st)).into_owned();
            vectorcraft_format::put_clipping_paths(&mut d, vectorcraft_doc::ClippingPathAt::First);
            Ok(serde_json::to_value(&d).unwrap_or(Value::Null))
        }),
        cmd!(
            "document.setUnits",
            "Units",
            ["File", "Document Setup"],
            None,
            "{units: \"Points\"|\"Picas\"|\"Inches\"|\"Millimeters\"|\"Centimeters\"|\"Pixels\"|\"Feet & Inches\"|\"Meters\"|\"Yards\"|\"Feet\"} the document's units: every length the UI shows and reads (General)",
            has_doc,
            set_units
        ),
        cmd!(
            "document.switchUnits",
            "Switch Units",
            [],
            Some("Cmd+Alt+Shift+U"),
            "{} the document's units become the next of Points, Picas, Inches, Millimeters, Centimeters, Pixels, Feet & Inches, Meters, Yards and Feet (the order a right-click on a ruler lists them), Feet going back to Points; one undo step. In the window, while the current workspace sets the General unit, this changes the workspace's unit until Reset and leaves the document's units as they were → {units}",
            has_doc,
            switch_units
        ),
        cmd!(
            query "document.rulerOrigin",
            "Ruler Origin",
            [],
            None,
            "{artboard?: index=0 (the active artboard, which artboard rulers measure from)} → {x, y} the rulers' zero point, in absolute document points",
            has_doc,
            ruler_origin
        ),
        cmd!(
            "document.setRulerOrigin",
            "Ruler Origin",
            [],
            None,
            "{x, y, artboard?: index=0} set the rulers' zero point in absolute document points: the document's with global rulers, that artboard's with artboard rulers (it moves with the artboard); art, guides and command coordinates stay in place",
            has_doc,
            set_ruler_origin
        ),
        cmd!(
            "document.resetRulerOrigin",
            "Reset Ruler Origin",
            [],
            None,
            "{artboard?: index=0} reset the rulers' zero point to that artboard's top-left corner (with artboard rulers, that artboard's own zero point)",
            has_doc,
            reset_ruler_origin
        ),
        cmd!(
            "view.globalRulers",
            "Change to Global Rulers",
            ["View", "Rulers"],
            Some("Cmd+Alt+R"),
            "{global?: bool (default: toggle)} global rulers measure the whole document from one zero point; artboard rulers (a new document's) from the active artboard's top-left corner, or the zero point set for it. Saved with the document → {global}",
            has_doc,
            global_rulers
        ),
        cmd!(
            "edit.dropSelection",
            "Drop Artwork",
            [],
            None,
            "{sourceDocument: uid, ids: [id…], grab: [x,y], at: [x,y], profileMismatch?: as edit.paste} copy 1–10000 editable source objects from an open document to the active document, preserving their stacking order (whatever order ids has), the grab point and clipboard, as one undo step; members of a compound path are copied as paths of their own, or as the compound path when ids includes all members and the source has no isolated compound path; colors from a document with another RGB or CMYK profile keep their numbers or convert as profileMismatch says, else as edit.colorSettings' policy of their model says (as edit.paste; clipboard.profileMismatch {sourceDocument, ids} lists them, and with askMismatchPaste on the desktop app asks first) → {ids, added, merged, renamed, profileMismatch?}",
            has_doc,
            drop_selection
        ),
        cmd!(
            "edit.undo",
            "Undo",
            ["Edit"],
            Some("Cmd+Z"),
            "{transformAgainFollowsHistory?: bring back what Transform Again repeated before the step (default: the preference of that name)}",
            can_undo,
            undo
        ),
        cmd!(
            "edit.redo",
            "Redo",
            ["Edit"],
            Some("Cmd+Shift+Z"),
            "{transformAgainFollowsHistory?: bring back what Transform Again repeated after the step (default: the preference of that name)}",
            can_redo,
            redo
        ),
        cmd!(
            "edit.clearHistory",
            "Clear History",
            [],
            None,
            "{} remove every undo and redo step of the active document (the History panel menu's Clear History): the document stays as it is, and clearing is not an undo step → {cleared: the number of steps removed}",
            can_clear_history,
            clear_history
        ),
        cmd!(
            "edit.newDocumentFromState",
            "New Document from State",
            [],
            None,
            "{index?: a row of the History panel (0: the oldest state kept; default: the current state), created?: Unix seconds|null (File Info's created date; default now, recorded in the journal so a replay matches)} make a new document holding the art as it was at that state, and make it the active document (the History panel's New Document from State button). The new document is named with the next Untitled-N, has nothing selected and no steps to undo or redo, is marked unsaved and links to the same files. It is out of symbol, opacity-mask and pattern editing, with the art drawn in a pattern's tile stored in the pattern as object.pattern.done stores it. The source document and its steps stay as they are, except that typing or a drag in progress is first kept as a step, as edit.undo keeps it; `index` names the row as it was listed before that. A dialog preview is canceled, and the current row uses the confirmed art. An index that names no state is an error and changes nothing → {index: the new document's, title}",
            has_doc,
            new_document_from_state
        ),
        cmd!(
            "edit.undoGroup.begin",
            "Begin Undo Group",
            [],
            None,
            "{label?: string, owner?: string (a name the caller makes up for this group), documents?: [index…] (the zero-based indexes of open documents the group holds in place of the active document; a recorded action leaves it out, so a begin in a batch then takes the active document;recorded for journal playback), joined?: n (the number that an earlier begin gave, without label, owner or documents: begins nothing, and `open` in the reply says whether that group or step is still open, whichever document is active)} until edit.undoGroup.end, the edits made in the document active at the begin, and in each document opened or created before then (also when no document is open; the edits of a command that opens a document and edits it stay that command's undo step), are one undo step in that document, named `label` (else after its first edit); in a document that was open before the begin and is switched to (document.activate), each edit stays its own undo step: for automation, such as MCP command_batch with `atomic` (#1163). With `owner`, an edit.undoGroup.end that names another owner leaves the group open, and the begin opens none while a group is open or while a step is being made in the active document that the edits would join (such as a number that the user drags in the Transform panel, but not typing, a drag with a tool other than the Quick Pen or a dialog's preview), so that the edits belong to that group or step → {began, number?: the number of the group that it began, joined?: the number of that group or step, when the begin opens none; a number stays the same until the group or step ends. A begin that joins a step returns both when no group is open: `number` is then that of a group for the documents opened while the step is open, whose edits are one undo step in each until the end with that owner, added?: true when the open group was begun in another document and now takes the edits of the active document too} with `owner`. A begin without an owner joins an open group, which keeps its owner. The desktop and web apps end a group with an owner when a control request begins one for another owner after they were idle for 10 seconds, and once they were idle for 60 seconds (while a request runs or waits for its answer, keys or pointer moves that a request queued wait for the window, a script or a plug-in runs, or the user drags a value in a step of the group, the group stays open and later edits join it); the desktop app also ends it when a request kept it busy until more than 60 seconds after it arrived. A preview, or a step of a command.batch that runs as a preview, cannot begin one",
            always,
            undo_group_begin
        ),
        cmd!(
            "edit.undoGroup.end",
            "End Undo Group",
            [],
            None,
            "{cancel?: bool, owner?: string} close the undo group: its edits stay one undo step or, with `cancel`, are undone and the prior Redo steps return; with `owner`, only the group that edit.undoGroup.begin began with that owner, and with no such group open nothing changes → {closed: [the numbers of the groups and steps that it closed]}, and with `owner` {ended, closed? (left out when nothing ended)}; a preview, or a step of a command.batch that runs as a preview, cannot close one",
            always,
            undo_group_end
        ),
        cmd!(
            "edit.cut",
            "Cut",
            ["Edit"],
            Some("Cmd+X"),
            "{artboard?: index (the source artboard for copied objects), selectedArtboards?: [n…], art?: bool, lockedAndHidden?: bool (the Artboard tool chosen, as artboard.cut)} (as edit.copy) removes the objects it copies, in one undo step: a compound-path member selected on its own leaves the compound's other members in the compound (selected ruler guides go too; the Artboard tool chosen, or selectedArtboards given: artboard.cut); refused while an object of a symbol instance's art is selected, and when edit.paste would refuse the objects for the opacity mask they share",
            has_selection_guides_or_artboard_tool,
            cut
        ),
        cmd!(
            "edit.copy",
            "Copy",
            ["Edit"],
            Some("Cmd+C"),
            "{artboard?: index (source artboard, defaulting to the artboard containing the selection center. Artwork wholly on the pasteboard has no source artboard), selectedArtboards?: [n…] (the artboards the Artboard tool had selected, which the journal records for a replay; it runs artboard.copy with any tool chosen), art?: bool (default: the Artboard tool's moveArt option; the journal records it beside selectedArtboards), lockedAndHidden?: bool (the Artboard tool chosen, as artboard.copy)} the selection with what it uses (a compound-path member selected on its own, whole or in part, with Direct or Group Selection, is copied as an ordinary path with the compound's paint, transparency, opacity mask, fill rule and graphic style link (while it has that style's look), a gradient keeping the compound's fit; the compound is copied when it is selected, or when every member is selected whole outside isolation mode), and the selected ruler guides (pasted on the layer new art goes to, moved as the objects are; alone, where they were); the Artboard tool chosen: artboard.copy; with an object of a symbol instance's art selected, the instance is copied whole → {copied, guides}",
            has_selection_guides_or_artboard_tool,
            copy
        ),
        cmd!(
            "edit.paste",
            "Paste",
            ["Edit"],
            Some("Cmd+V"),
            "{center?: [x, y], artboardsAt?: [x, y], dx?, dy?, swatchConflict?, profileMismatch?: \"preserveNumbers\"|\"convert\"|{rgb?, cmyk?}} paste centred on `center` (the app passes the view centre) by the bounds the objects have once they are pasted, else offset by dx/dy (default: the Paste Offset preference); copied artboards and their art ignore `center`, dx and dy. Pasting brings the image blobs, symbols, patterns, global and spot swatches (with the tint swatches of the tints used), gradient swatches, graphic styles, character and paragraph styles, brushes and composite fonts the objects use; one of the same name that differs, an image, symbol, pattern or brush whose name the document or the copied art uses for one it does not have, or a composite font named like an installed font, comes in renamed. swatchConflict, for a swatch whose name the document gives another colour (clipboard.conflicts): \"merge\" (default: the objects take the document's swatch; legend labels in a pie's wedges that it turns dark or light take a redraw's contrast, unless their fill is their own, also for a pie in the art of a symbol, pattern, brush or graph design the paste brings) | \"add\" (paste renames the incoming swatch and its plate in each separated image) | {name: \"merge\"|\"add\"}. profileMismatch, for colors copied from a document whose RGB or CMYK profile is not this document's (clipboard.profileMismatch): \"preserveNumbers\" keeps their numbers, \"convert\" converts them into this document's profile with the working intent, and {rgb?, cmyk?} gives one of those for each model (default, also for a model left out and for null: as the model's policy of edit.colorSettings says; any other value is an error; colors whose source or destination profile is not available keep their numbers, also with \"convert\" (clipboard.profileMismatch's convertible: false); every paste command takes it, and the reply's profileMismatch lists [{model, clipboard, document, choice, blackPointCompensationSkipped?}] and warning reports skipped black-point compensation). In a document in CMYK mode, RGB colors of objects copied from another document or from outside one then become CMYK through its color settings, as Document Color Mode converts them, also after profileMismatch keeps their numbers and when their profile is not available; Gray, Lab and Lab spot colors keep their models, and objects pasted back into the document they were copied from keep RGB colors in RGB. Threaded type copied with every frame of its thread is linked to its own pasted frames in the same order; frames copied without the rest of their thread paste unlinked with the text they hold (every paste command). With Paste Remembers Layers on (layer.pasteRemembersLayers), objects go back into the layers and sublayers they came from (by the names of the layer and the layers around it in another document; a missing sublayer is made inside its layer; a hidden or locked one is an error and nothing is pasted, except the Screen Print Marks layer for the marks copied with their artboard). While an opacity mask is edited, objects go into the mask and art copied with artboards still goes back into its own layers. Artboards copied with artboard.copy come with their art, together right of the last artboard as they lay, or centered on `artboardsAt` (the Artboard tool's canvas menu passes the right-click point; a value that is not [x, y] is an error) (the other paste commands but Paste on All Artboards: where they were), their art back in the layers it came from, and the Artboard tool, when chosen, selects them. In Draw Inside (view.drawMode) the objects go inside the object drawn into, as new art does, and Paste Remembers Layers doesn't apply; edit.pasteInPlace and edit.pasteOnAllArtboards do the same, and in Draw Behind they go behind the selection as edit.pasteInBack puts them; edit.pasteInFront and edit.pasteInBack ignore the drawing mode. Pasted objects that share an opacity mask, as paths copied out of a compound path do, share one copy of it. A file holds the mask once for each of them: every paste command is an error when the masks of its objects after the first would hold more than 250,000 objects there → {ids, artboard: the first new artboard's index or null, artboards: the new artboards' indices, added: resources added, merged: conflicts merged, renamed: [{kind, from, to}], warnings?: [text] (every paste command: those the clipboard.importSvg, importPdf, importEps, importEmf or importCad that loaded the objects gave, and those of clipboard.importImage's image, which each paste takes in by this document's color settings and policies; this command also warns of objects it could not center on `center`, as where the canvas has no room for them around it; pixel-aligned art counts as centered up to half a point away)}",
            has_clipboard,
            |s, p| paste(s, p, PasteMode::Offset)
        ),
        cmd!(
            "edit.pasteInFront",
            "Paste in Front",
            ["Edit"],
            Some("Cmd+F"),
            "{swatchConflict?, profileMismatch? (as edit.paste), artboard?: index (the active artboard: the objects go where they were on the artboard they were copied from, on this one), artboards?: [index…] (a copy on each of these artboards, placed as on `artboard`, the copies in artboard order; `artboard` wins when both are given; default while the Artboard tool is chosen with several artboards selected: those; art copied from no artboard keeps its place on the first and its offset to it on the others; an index the document lacks, a repeated one or an empty list is an error)} paste in place just above the top selected object, or on top of the current layer when nothing is selected (resources and layers as edit.paste) → {ids, added, merged, renamed}",
            has_clipboard,
            |s, p| paste(s, p, PasteMode::Front)
        ),
        cmd!(
            "edit.pasteInBack",
            "Paste in Back",
            ["Edit"],
            Some("Cmd+B"),
            "{swatchConflict?, profileMismatch?, artboard?: index, artboards?: [index…] (as edit.pasteInFront)} paste in place just below the bottom selected object, or at the bottom of the current layer when nothing is selected (resources and layers as edit.paste) → {ids, added, merged, renamed}",
            has_clipboard,
            |s, p| paste(s, p, PasteMode::Back)
        ),
        cmd!(
            "edit.pasteInPlace",
            "Paste in Place",
            ["Edit"],
            Some("Cmd+Shift+V"),
            "{swatchConflict?, profileMismatch?, artboard?: index, artboards?: [index…] (as edit.pasteInFront)} paste where the objects were copied (resources, layers and drawing modes as edit.paste) → {ids, added, merged, renamed}",
            has_clipboard,
            |s, p| paste(s, p, PasteMode::InPlace)
        ),
        cmd!(
            "edit.pasteOnAllArtboards",
            "Paste on All Artboards",
            ["Edit"],
            Some("Cmd+Alt+Shift+V"),
            "{swatchConflict?, profileMismatch? (as edit.paste)} paste a copy on every artboard at the offset the objects had to the artboard they were copied from (resources, layers and drawing modes as edit.paste) → {ids, added, merged, renamed}",
            has_clipboard,
            |s, p| paste(s, p, PasteMode::AllArtboards)
        ),
        cmd!(
            "edit.clear",
            "Clear",
            ["Edit"],
            Some("Delete"),
            "{ids?, guides?: bool (with ids: also delete the selected ruler guides), keepJoined?: bool (without ids: the direct-selected anchors of a path with no selected segment are removed as path.removeAnchors removes them, without opening the path, and the next anchor along is selected (the one before at an open path's end); default: prefs deleteKeepsPathsJoined), keepEmpty?: bool (keep a compound path left with no members), points?: [{id, index | points: [index…]}…] (anchors of top object envelopes to remove), meshPoints?: [{id, index | points: [index…]}…] (points of gradient meshes and envelopes to remove, numbered as in object.mesh.movePoint; mutually exclusive with points and ids; default when both lists are omitted: picked points the active tool holds on a selected object, unless all of its points are picked)} delete the objects `ids`, else the selection (fully selected objects and direct-selected anchors together, else ruler guides; a compound-path member selected on its own is deleted alone, and a compound left with no members goes too unless keepEmpty; an object named in either point list stays selected: a gradient mesh or a mesh or warp envelope loses the interior mesh lines through those points (a warp becomes a mesh envelope; corners alone are an error), and a top object envelope loses those anchors of its outline, their neighbors joined; at least 3 must be left in its outline's largest subpath, another subpath left with one anchor is removed too; one that is hidden, locked or inside a selected object is refused); a clipping group or layer left without art releases its mask in the same undo step, even when ruler guides or empty sublayers remain; without ids, refused while an object of a symbol instance's art is selected or if a picked point index is out of range",
            has_selection_or_guides,
            clear
        ),
        cmd!(
            "edit.duplicate",
            "Duplicate",
            ["Edit"],
            None,
            "{ids?: [id…] (selected first; default: the selection), dx?, dy?} duplicate the selection in place (offset optional); the copies of objects that share an opacity mask share one copy of it",
            has_selection,
            duplicate
        ),
    ]
}

fn file_close(s: &mut Session, p: &Value) -> Result<Value> {
    let i = opt_u64(p, "file.close", "index")?.map(index).or(s.active_index()).ok_or(EngineError::NoDocument)?;
    if !s.close_document(i) {
        return Err(bad("file.close", "no such document"));
    }
    ok()
}

fn doc_list(s: &mut Session, _: &Value) -> Result<Value> {
    let documents: Vec<_> =
        s.documents().iter().enumerate().map(|(index, d)| json!({"index": index, "title": d.title(), "dirty": d.is_dirty()})).collect();
    Ok(json!({"documents": documents, "activeIndex": s.active_index()}))
}

fn doc_activate(s: &mut Session, p: &Value) -> Result<Value> {
    let i = match p.get("index") {
        None | Some(Value::Null) => return Err(bad("document.activate", "missing index")),
        Some(v) => v.as_u64().map(index).ok_or_else(|| bad("document.activate", "`index` must be a whole number"))?,
    };
    if s.set_active(i) { ok() } else { Err(bad("document.activate", "no such document")) }
}

fn doc_set_saved(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "document.setSaved";
    let i = opt_u64(p, C, "index")?.map(index).or(s.active_index()).ok_or(EngineError::NoDocument)?;
    let saved = match p.get("saved") {
        None | Some(Value::Null) => return Err(bad(C, "missing `saved`: true or false")),
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(bad(C, "`saved` must be true or false")),
    };
    let uid = s.documents().get(i).map(|d| d.uid).ok_or_else(|| bad(C, "no such document"))?;
    let st = s.document_mut(uid).ok_or_else(|| bad(C, "no such document"))?;
    if st.is_dirty() == saved {
        if saved {
            st.mark_saved();
        } else {
            st.mark_unsaved();
        }
    }
    ok()
}

fn doc_move(s: &mut Session, p: &Value) -> Result<Value> {
    let n = s.documents().len();
    let from = match p.get("from") {
        None | Some(Value::Null) => s.active_index().ok_or(EngineError::NoDocument)?,
        Some(v) => v.as_u64().map(index).ok_or_else(|| bad("document.move", "`from` must be a non-negative integer"))?,
    };
    if from >= n {
        return Err(bad("document.move", "no such document"));
    }
    let to = match p.get("to") {
        None | Some(Value::Null) => return Err(bad("document.move", "missing `to`: a non-negative integer")),
        Some(v) => v.as_u64().map(index).ok_or_else(|| bad("document.move", "`to` must be a whole number"))?,
    };
    let to = to.min(n.saturating_sub(1));
    if !s.move_document(from, to) {
        return Err(bad("document.move", "no such document"));
    }
    Ok(json!({ "index": to }))
}

fn doc_node(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "document.node")?.ok_or_else(|| bad("document.node", "missing id"))?;
    let mut opts = slice_opts(p, "document.node")?;
    let summary = switch_or(p, "summary", false, "document.node")?;
    if !summary && (opts.depth.is_some() || opts.child_limit.is_some()) {
        // The full object JSON is never truncated: a slice without `summary` would
        // otherwise silently return the whole subtree.
        return Err(bad("document.node", "`depth` and `childLimit` slice the summary: pass `summary: true`"));
    }
    let doc = &s.doc()?.doc;
    let n = doc.node(id).ok_or(EngineError::NoNode(id))?;
    let parent = doc.parent_of(id).and_then(|p| doc.node(p));
    opts.compound_member = parent.is_some_and(|p| matches!(p.kind, vectorcraft_doc::NodeKind::Compound { .. }));
    opts.clipping_path = parent.and_then(vectorcraft_doc::Node::clipping_path).is_some_and(|c| c.id == id);
    if summary {
        return Ok(inspect::node_summary_opts(n, opts, &doc.symbol_boxes()));
    }
    // The wire format encodes non-path clipping masks by child order.
    let mut wire = n.clone();
    doc.overrides_to_file_order(&mut wire);
    wire.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    Ok(serde_json::to_value(wire).unwrap_or(Value::Null))
}

/// Most node ids `document.inspect {ids}` takes.
const MAX_INSPECT_IDS: usize = 10_000;

fn doc_inspect(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "document.inspect";
    let opts = slice_opts(p, C)?;
    let ids = match p.get("ids") {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) if a.len() > MAX_INSPECT_IDS => return Err(bad(C, format!("`ids` takes at most {MAX_INSPECT_IDS} ids"))),
        Some(_) => Some(checked_ids_param(s, p, "ids", C)?),
    };
    let kind = match p.get("kind") {
        None | Some(Value::Null) => None,
        Some(Value::String(k)) => Some(k.clone()),
        Some(_) => return Err(bad(C, "`kind` must be a string")),
    };
    let scope = inspect::Scope { ids, kind, limit: opt_u64(p, C, "limit")?, offset: opt_u64(p, C, "offset")?.unwrap_or(0) };
    Ok(inspect::document_scoped(s, opts, &scope))
}

/// `depth` / `childLimit` for a summary read: absent (or null) means no limit.
fn slice_opts(p: &Value, cmd: &str) -> Result<inspect::SummaryOpts> {
    Ok(inspect::SummaryOpts { depth: opt_u64(p, cmd, "depth")?, child_limit: opt_u64(p, cmd, "childLimit")?, ..Default::default() })
}

/// An optional count: absent (or null) is `None`; a present value that is not a
/// non-negative integer is rejected rather than silently reinterpreted.
fn opt_u64(p: &Value, cmd: &str, key: &str) -> Result<Option<u64>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_u64().map(Some).ok_or_else(|| bad(cmd, format!("`{key}` must be a non-negative integer"))),
    }
}

fn doc_find(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "document.find";
    // A filter of the wrong type is an error, not dropped: dropping it would widen the search.
    let needle = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(v.to_lowercase()).filter(|v| !v.is_empty())),
        Some(_) => Err(bad(C, format!("`{key}` must be a string"))),
    };
    let rect = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match finite_numbers::<4>(v) {
            Some([x, y, w, h]) if w >= 0.0 && h >= 0.0 => Ok(Some(craft_geom::Rect::new(x, y, x + w, y + h))),
            _ => Err(bad(C, format!("`{key}` must be [x, y, width, height]: four finite numbers, width and height not negative"))),
        },
    };
    let bound = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|n| n.is_finite() && *n >= 0.0).map(Some).ok_or_else(|| bad(C, format!("`{key}` must be a number not below 0"))),
    };
    let range = |name: &str| -> Result<inspect::FindRange> {
        let (min_key, max_key) = (format!("min{name}"), format!("max{name}"));
        let r = inspect::FindRange { min: bound(&min_key)?, max: bound(&max_key)? };
        if let (Some(min), Some(max)) = (r.min, r.max)
            && min > max
        {
            return Err(bad(C, format!("`{min_key}` is greater than `{max_key}`")));
        }
        Ok(r)
    };
    let anchors = range("Anchors")?;
    if [anchors.min, anchors.max].iter().flatten().any(|n| n.fract() != 0.0) {
        return Err(bad(C, "`minAnchors` and `maxAnchors` must be whole numbers"));
    }
    let filter = inspect::FindFilter {
        name: needle("name")?,
        kind: needle("kind")?,
        text: needle("text")?,
        within: rect("within")?,
        intersects: rect("intersects")?,
        width: range("Width")?,
        height: range("Height")?,
        thickness: range("Thickness")?,
        area: range("Area")?,
        anchors,
    };
    if filter.is_empty() {
        return Err(bad(
            C,
            "give at least one of `name`, `kind`, `text`, `within`, `intersects`, `minWidth`, `maxWidth`, `minHeight`, `maxHeight`, `minThickness`, `maxThickness`, `minArea`, `maxArea`, `minAnchors`, `maxAnchors`",
        ));
    }
    let select = match p.get("select") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(C, "`select` must be true or false"))?,
    };
    let limit = opt_u64(p, C, "limit")?.unwrap_or(100);
    let (matches, ids) = inspect::find_nodes(&s.doc()?.doc, &filter, limit);
    let mut reply = json!({"matches": matches, "total": ids.len()});
    if select {
        reply["selected"] = select_found(s, p, &ids)?["count"].clone();
        s.journal_query();
    }
    Ok(reply)
}

/// Select the objects among `ids` that Select All and the objects inside them take (none hidden or
/// locked, nor inside a hidden or locked one), leaving out those inside another of them and the
/// members of compound paths, unless a compound path is isolated. Select > Reselect repeats
/// `document.find` with `p`.
fn select_found(s: &mut Session, p: &Value, ids: &[NodeId]) -> Result<Value> {
    let st = s.doc()?;
    let compound = |n: &Node| matches!(n.kind, vectorcraft_doc::NodeKind::Compound { .. });
    let members = st.isolation.and_then(|i| st.doc.ancestry(i)).is_some_and(|a| a.iter().any(|i| st.doc.node(*i).is_some_and(compound)));
    let found: BTreeSet<NodeId> = ids.iter().copied().collect();
    super::select::select_where(s, "document.find", p, |_, n, parent| found.contains(&n.id) && (members || !parent.is_some_and(compound)))
}

/// Render an artboard at an image's size, drawn as a PNG export draws it (linked images and placed
/// documents from their files, the artboard's background color behind its art, without the layer of
/// symbol or opacity mask editing, with the export's warnings), and measure how far the two are
/// apart: both flattened on `background`, the root mean square of the R, G and B
/// differences (0–1), and the pixels with a channel that differs by more than `threshold`.
#[cfg(not(target_arch = "wasm32"))]
fn doc_compare(s: &mut Session, p: &Value) -> Result<Value> {
    use vectorcraft_render::encode::png;
    const C: &str = "document.compare";
    let path = str_param(p, "path").ok_or_else(|| bad(C, "missing `path`"))?;
    let diff_path = match p.get("diffPath") {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) => Some(v.as_str()),
        Some(_) => {
            let key = "diffPath";
            return Err(bad(C, format!("`{key}` must be a string")));
        }
    };
    let background = match p.get("background") {
        None | Some(Value::Null) => [255; 3],
        Some(v) => match super::fileio::background(v) {
            Ok(Some(rgb)) => rgb,
            _ => return Err(bad(C, format!("background {v}: a color such as \"#808080\""))),
        },
    };
    let threshold = match p.get("threshold") {
        None | Some(Value::Null) => 0.08,
        Some(v) => v.as_f64().filter(|t| (0.0..=1.0).contains(t)).ok_or_else(|| bad(C, "`threshold` must be a number from 0 to 1"))?,
    };
    let doc = &s.doc()?.doc;
    let count = doc.artboards.len();
    let i = opt_u64(p, C, "artboard")?.unwrap_or(0);
    let (artboard, region) = usize::try_from(i)
        .ok()
        .and_then(|i| Some((i, doc.artboards.get(i)?.rect)))
        .ok_or_else(|| bad(C, format!("no artboard {i} (0-based; the document has {count})")))?;
    if let Some(d) = diff_path {
        crate::file_access::check_write(d).map_err(EngineError::Other)?;
    }
    let image = compare_image(path)?;
    let (iw, ih) = image.dimensions();
    // The image's width sets the scale; its height may differ from the artboard's at that scale by
    // the pixel the rounding of a render takes.
    let scale = f64::from(iw) / region.width();
    let rendered_height = region.height() * scale;
    if iw == 0 || ih == 0 || !rendered_height.is_finite() || (rendered_height - f64::from(ih)).abs() > 1.0 {
        let (rw, rh) = (iw, rendered_height.round());
        return Err(bad(
            C,
            format!("the image is {iw} × {ih} pixels and the artboard at that width is {rw} × {rh} pixels: their proportions differ"),
        ));
    }
    vectorcraft_render::raster_size(region, scale).map_err(|e| bad(C, e))?;
    vectorcraft_render::raster_size(craft_geom::Rect::new(0.0, 0.0, f64::from(iw), f64::from(ih)), 1.0).map_err(|e| bad(C, e))?;
    let view = Affine::scale(scale) * Affine::translate((-region.x0, -region.y0));
    let opts = super::rasterfx::png_export_render_options(s, background);
    // As a PNG export draws it (linked images and placed documents from their files, not the
    // previews saved for them, the artboard's color behind the art and no editing layer), with the
    // notes it gives.
    let base = super::links::LinkBase::of(s.doc()?);
    let (rendered, warnings) = super::rasterfx::with_png_export_warnings(doc, base, artboard, None, |full| {
        vectorcraft_render::Renderer::new().render(full, iw, ih, view, &opts)
    });
    // A canceled render stops drawing: the picture is not whole.
    vectorcraft_doc::cancel::check()?;
    let rendered = rendered.to_straight();
    let flat = |px: &[u8; 4]| {
        let a = u32::from(px[3]);
        [0, 1, 2].map(|k| ((u32::from(px[k]) * a + u32::from(background[k]) * (255 - a) + 127) / 255) as u8)
    };
    let row = iw as usize * 4;
    let limit = threshold * 255.0;
    let (mut squares, mut over) = (0.0f64, 0u64);
    let mut diff = diff_path.map(|_| Vec::with_capacity(row * ih as usize));
    for (a, b) in rendered.chunks_exact(row).zip(image.as_raw().chunks_exact(row)) {
        vectorcraft_doc::cancel::check()?;
        for (pa, pb) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
            let (fa, fb) = (flat(pa), flat(pb));
            let d = [0, 1, 2].map(|k| fa[k].abs_diff(fb[k]));
            squares += d.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>();
            if d.iter().any(|&x| f64::from(x) > limit) {
                over += 1;
            }
            if let Some(out) = &mut diff {
                out.extend_from_slice(&[d[0], d[1], d[2], 255]);
            }
        }
    }
    let total = u64::from(iw) * u64::from(ih);
    let rmse = (squares / (total as f64 * 3.0)).sqrt() / 255.0;
    let mut out = json!({
        "width": iw,
        "height": ih,
        "rmse": (rmse * 1e6).round() / 1e6,
        "over": over,
        "total": total,
        "threshold": threshold,
    });
    if let (Some(d), Some(pixels)) = (diff_path, diff) {
        let bytes = png::encode(&pixels, iw, ih, &png::PngOptions { ppi: None, interlaced: false }).map_err(EngineError::Other)?;
        super::fileio::write_data_file(s, d, &bytes, C)?;
        out["diffPath"] = json!(d);
    }
    if !warnings.is_empty() {
        out["warnings"] = json!(warnings);
    }
    Ok(out)
}

/// The image `document.compare` reads from `path` (through the automation read root), as straight
/// RGBA: a PNG, JPEG, WebP, TIFF or BMP within the allocation an opened image may take.
#[cfg(not(target_arch = "wasm32"))]
fn compare_image(path: &str) -> Result<image::RgbaImage> {
    const C: &str = "document.compare";
    let bytes = super::fileio::read_file(path)?;
    if let Some((w, h)) = vectorcraft_doc::cmyk::oversized_tiff(&bytes) {
        return Err(bad(C, format!("an image of {w} × {h} pixels is too large to draw")));
    }
    let format = craft_image_codecs::detect(&bytes);
    let readable = [
        craft_image_codecs::Format::Png,
        craft_image_codecs::Format::Jpeg,
        craft_image_codecs::Format::WebP,
        craft_image_codecs::Format::Tiff,
        craft_image_codecs::Format::Bmp,
    ];
    let Some(format) = format.filter(|f| readable.contains(f)) else {
        return Err(bad(C, format!("{path}: not a PNG, JPEG, WebP, TIFF or BMP image")));
    };
    let mut opts = craft_image_codecs::DecodeOptions::default();
    opts.limits.max_alloc = vectorcraft_doc::MAX_RASTER_ALLOC;
    opts.limits.max_pixels = vectorcraft_doc::MAX_RASTER_ALLOC / 4;
    let img = match craft_image_codecs::decode_as_with(format, &bytes, &opts) {
        Ok(img) => img,
        Err(craft_image_codecs::CodecError::LimitExceeded(_)) => {
            return Err(bad(C, "image is too large to draw"));
        }
        Err(e) => return Err(bad(C, format!("{path}: {e}"))),
    };
    let (w, h) = img.dimensions();
    image::RgbaImage::from_raw(w, h, img.to_rgba8()).ok_or_else(|| bad(C, format!("{path}: invalid pixel buffer")))
}

#[cfg(target_arch = "wasm32")]
fn doc_compare(_: &mut Session, _: &Value) -> Result<Value> {
    Err(bad("document.compare", "comparing with an image file isn't available in the browser"))
}

/// Document Setup's units (also `document.setup {units}`).
fn set_units(s: &mut Session, p: &Value) -> Result<Value> {
    let u = str_param(p, "units").and_then(Unit::named).ok_or_else(|| bad("document.setUnits", "unknown units"))?;
    s.set_document_units(u)?;
    ok()
}

/// Switch Units: the unit after the document's in [`Unit::ALL`], wrapping around.
fn switch_units(s: &mut Session, _: &Value) -> Result<Value> {
    let now = s.doc()?.doc.units;
    let next = Unit::ALL.iter().position(|u| *u == now).and_then(|i| Unit::ALL.get((i + 1) % Unit::ALL.len())).copied().unwrap_or_default();
    s.set_document_units(next)?;
    Ok(json!({ "units": next.label() }))
}

/// The `artboard` param of the ruler origin commands: an artboard index, 0 when left out or null. A
/// value that is not a whole number is "`artboard` must be a whole number"; one past the artboards
/// is "index out of range".
fn artboard_param(s: &Session, p: &Value, c: &str) -> Result<usize> {
    let index = super::index_opt(p, "artboard", c)?.unwrap_or(0);
    if index >= s.doc()?.doc.artboards.len() {
        return Err(bad(c, "index out of range"));
    }
    Ok(index)
}

fn ruler_origin(s: &mut Session, p: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    // A document without artboards measures from its global zero point.
    let index =
        if d.artboards.is_empty() && p.get("artboard").is_none_or(Value::is_null) { 0 } else { artboard_param(s, p, "document.rulerOrigin")? };
    Ok(json!(s.doc()?.doc.ruler_origin_for(index)))
}

fn set_ruler_origin(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "document.setRulerOrigin";
    let origin = Point::new(f64_req(p, "x", C)?, f64_req(p, "y", C)?);
    let index = if s.doc()?.doc.rulers == RulerMode::Global && p.get("artboard").is_none_or(Value::is_null) { 0 } else { artboard_param(s, p, C)? };
    change_ruler_origin(s, index, Some(origin), "Ruler Origin")
}

fn reset_ruler_origin(s: &mut Session, p: &Value) -> Result<Value> {
    let index = artboard_param(s, p, "document.resetRulerOrigin")?;
    change_ruler_origin(s, index, None, "Reset Ruler Origin")
}

/// Move the rulers' zero point to `origin`, or back to artboard `index`'s top-left corner: the
/// document's (global rulers) or that artboard's (artboard rulers, kept as an offset from its
/// corner so it follows the artboard).
fn change_ruler_origin(s: &mut Session, index: usize, origin: Option<Point>, label: &str) -> Result<Value> {
    let d = &s.doc()?.doc;
    let global = d.rulers == RulerMode::Global;
    let corner = d.artboards.get(index).map(|ab| Point::new(ab.rect.x0, ab.rect.y0));
    let target = origin.or(corner).unwrap_or(Point::ZERO);
    let limit = d.coord_limit();
    if !target.is_finite() || target.x.abs() > limit || target.y.abs() > limit {
        return Err(EngineError::Other("result would exceed the canvas (coordinates out of range)".into()));
    }
    if global {
        if d.ruler_origin != target {
            s.edit(label, |d, _| {
                d.ruler_origin = target;
                Ok(())
            })?;
        }
        return Ok(json!(target));
    }
    let Some((id, corner)) = d.artboards.get(index).map(|ab| ab.id).zip(corner) else {
        return Err(bad("document.setRulerOrigin", "index out of range"));
    };
    let offset = Some(target - corner).filter(|o| *o != Vec2::ZERO);
    if d.artboard_ruler_origins.get(&id).copied() != offset {
        s.edit(label, |d, _| {
            // Origins of artboards that no longer exist go too.
            let ids: BTreeSet<u32> = d.artboards.iter().map(|ab| ab.id).collect();
            d.artboard_ruler_origins.retain(|id, _| ids.contains(id));
            match offset {
                Some(o) => d.artboard_ruler_origins.insert(id, o),
                None => d.artboard_ruler_origins.remove(&id),
            };
            Ok(())
        })?;
    }
    Ok(json!(target))
}

/// View › Rulers › Change to Global / Artboard Rulers.
fn global_rulers(s: &mut Session, p: &Value) -> Result<Value> {
    let current = s.doc()?.doc.rulers == RulerMode::Global;
    let global = match p.get("global") {
        None => !current,
        Some(v) => v.as_bool().ok_or_else(|| bad("view.globalRulers", "global must be true or false"))?,
    };
    if global != current {
        let label = if global { "Change to Global Rulers" } else { "Change to Artboard Rulers" };
        s.edit(label, |d, _| {
            d.rulers = if global { RulerMode::Global } else { RulerMode::Artboard };
            Ok(())
        })?;
    }
    Ok(json!({ "global": global }))
}

/// A typing session in progress (the Type tool previews the whole session as one interaction).
pub(crate) fn typing_in_progress(s: &Session) -> bool {
    s.active().and_then(|d| d.interaction.as_ref()).is_some_and(|it| it.label == "Typing" && it.preview.is_some())
}

/// The active document's interaction is a dialog's live preview ([`crate::Interaction::dialog_preview`]).
fn dialog_preview_open(s: &Session) -> bool {
    s.active().and_then(|d| d.interaction.as_ref()).is_some_and(|it| it.dialog_preview)
}

/// The number of the open step that the next edits in the active document belong to
/// ([`crate::interaction::new_step_id`]), which stays the same until that step ends: the undo group that something else
/// opened in the document, such as the one of a number that the user drags, else the group that `edit.undoGroup.begin`
/// began, else the live preview of a panel. Typing is no such step, and neither is the interaction that a batch runs its
/// steps in. An interaction that is set aside while the command runs ([`Session::outside_interaction`]) is none either,
/// because edits are made outside it.
fn open_step(s: &Session) -> Option<u64> {
    let st = s.active();
    let group = st.and_then(|st| st.undo_group.as_ref());
    // A group begun beside a step takes only the edits of the documents that have it open.
    let holds = |begun: &ExplicitUndoGroup| group.map_or(begun.beside.is_none(), |group| group.explicit);
    if let Some(begun) = s.explicit_undo_group.as_ref().filter(|begun| holds(begun)) {
        return Some(begun.id);
    }
    let preview = || st?.interaction.as_ref().filter(|it| s.batch_stash.is_none() && it.label != "Typing").map(|it| it.id);
    group.map(|group| group.id).or_else(preview)
}

fn undo_group_begin(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.undoGroup.begin";
    if s.previewing {
        return Err(bad(C, "an undo group does not begin in a preview"));
    }
    if let Some(joined) = p.get("joined").filter(|v| !v.is_null()) {
        let number = joined.as_u64().ok_or_else(|| bad(C, "`joined` must be the number that an earlier begin gave"))?;
        if ["label", "owner", "documents"].iter().any(|key| p.get(key).is_some_and(|v| !v.is_null())) {
            return Err(bad(C, "`joined` goes without `label`, `owner` and `documents`: it begins no group"));
        }
        return Ok(json!({ "began": false, "open": s.step_is_open(number) }));
    }
    let label = match p.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(l)) if !l.trim().is_empty() && l.chars().count() <= 200 => Some(l.trim().to_string()),
        Some(_) => return Err(bad(C, "`label` must be a non-empty name of at most 200 characters")),
    };
    let owner = undo_group_owner(p, C)?;
    let documents = if let Some(documents) = p.get("documents").filter(|v| !v.is_null()) {
        let indexes = documents.as_array().ok_or_else(|| bad(C, "`documents` must be a list of document indexes"))?;
        let mut included = BTreeSet::new();
        for index in indexes {
            let index =
                index.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| bad(C, "`documents` must be a list of document indexes"))?;
            let doc = s.documents().get(index).ok_or_else(|| bad(C, format!("`documents` index {index} names no open document")))?;
            included.insert(doc.uid);
        }
        Some(included)
    } else {
        None
    };
    s.forget_unused_undo_group();
    let begun = s.explicit_undo_group.as_ref().map(|begun| begun.id);
    if owner.is_some()
        && let Some(joined) = open_step(s).or(begun)
    {
        return Ok(join_open_step(s, joined, label, owner));
    }
    let id = s.begun_undo_group().map_or_else(new_step_id, |begun| begun.id);
    let reply = if owner.is_some() { json!({ "began": true, "number": id }) } else { Value::Null };
    // A begin that names no owner joins the group that is open, which stays its owner's to end.
    let owner = owner.or_else(|| s.undo_group_owner().map(str::to_owned));
    s.explicit_undo_group = Some(ExplicitUndoGroup { id, label, owner, beside: None, recorded: true });
    if let Some(documents) = documents {
        let outside: Vec<_> = s.documents().iter().map(|st| st.uid).filter(|uid| !documents.contains(uid)).collect();
        s.open_undo_groups_in_new_documents(&outside);
    } else {
        s.open_explicit_undo_group();
    }
    Ok(reply)
}

/// The reply to an `edit.undoGroup.begin` of `owner` whose edits belong to the open group or step with the number `joined`.
/// The group that an earlier begin began takes in the active document. Beside another step, when no group is begun, one of
/// `owner` begins that holds only the documents opened while the step is open, and the reply has its `number`.
fn join_open_step(s: &mut Session, joined: u64, label: Option<String>, owner: Option<String>) -> Value {
    let mut reply = json!({ "began": false, "joined": joined });
    let outside = s.active().is_some_and(|st| st.undo_group.is_none());
    match &mut s.explicit_undo_group {
        // The open group may have begun in another document, and this one was open then.
        Some(begun) if outside && begun.id == joined => {
            begun.beside = None;
            // The journal has no begin of the group yet: the entry of this one begins it in playback.
            let first_begin = (!std::mem::replace(&mut begun.recorded, true)).then(|| (begun.label.clone(), begun.owner.clone()));
            s.open_explicit_undo_group();
            if let Some((first_label, first_owner)) = first_begin {
                s.note_journal("owner", json!(first_owner));
                if first_label.is_some() || label.is_some() {
                    s.note_journal("label", json!(first_label));
                }
                // Without a list, playback opens the group in the active document, whatever list this begin gave.
                let documents = Some(s.begun_undo_group_documents()).filter(|documents| documents.len() > 1);
                s.note_journal("documents", json!(documents));
            }
            reply["added"] = json!(true);
        }
        Some(_) => {}
        None => {
            let id = new_step_id();
            s.explicit_undo_group = Some(ExplicitUndoGroup { id, label, owner, beside: Some(joined), recorded: false });
            reply["number"] = json!(id);
        }
    }
    reply
}

fn undo_group_end(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.undoGroup.end";
    let cancel = switch_or(p, "cancel", false, C)?;
    let owner = undo_group_owner(p, C)?;
    if s.previewing {
        return Err(bad(C, "an undo group does not end in a preview"));
    }
    if owner.is_none() {
        let closed = s.undo_group_numbers();
        s.end_undo_group(cancel);
        return Ok(json!({ "closed": closed }));
    }
    if s.explicit_undo_group.as_ref().is_none_or(|begun| begun.owner != owner) {
        return Ok(json!({ "ended": false }));
    }
    let Some(begun) = s.begun_undo_group().map(|begun| begun.id) else {
        // No document opened in the group that was begun beside a step.
        s.explicit_undo_group = None;
        return Ok(json!({ "ended": false }));
    };
    s.end_explicit_undo_group(cancel);
    Ok(json!({ "ended": true, "closed": [begun] }))
}

/// The `owner` of an undo group in the params `p` of `command`; `None` when they name none.
fn undo_group_owner(p: &Value, command: &str) -> Result<Option<String>> {
    match p.get("owner") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(owner)) if !owner.trim().is_empty() && owner.chars().count() <= 200 => Ok(Some(owner.clone())),
        Some(_) => Err(bad(command, "`owner` must be a non-empty name of at most 200 characters")),
    }
}

/// What is still in progress (typing, a drag) is a step of its own: keep it before the history
/// moves, so Undo takes back only that and Redo brings it back, instead of dropping it and undoing
/// the step before. As any new edit it ends the steps to redo, so Redo never swaps the document
/// under an interaction that would then preview on, or cancel to, the document from before (#1719).
/// A typing session also ends in the Type tool, whose caret and marked text (IME) must follow the
/// document. A preview that Real-time Drawing off left unapplied is applied first, as the tool's own
/// commit applies it; when it fails, the interaction is canceled. The applied preview's warning
/// goes to the running command's result or the tool's status messages, as the tool's own commit
/// reports it ([`Session::note_settled_preview_warnings`]). A dialog's live preview is canceled instead:
/// only the dialog's OK keeps its values. So is a gesture with a plug-in's tool, which only its
/// release keeps. Commands that ran on the preview, such as Copy, stay in the journal for their
/// effects outside the document.
pub(crate) fn settle_interaction(s: &mut Session) -> Result<()> {
    s.put_back_interaction();
    if !s.previewing && dialog_preview_open(s) {
        return s.discard_dialog_preview();
    }
    if s.plugin_tool_gesture() {
        s.drop_plugin_tool_gesture();
        return Ok(());
    }
    if s.active().is_some_and(|st| st.interaction.as_ref().is_some_and(|it| it.rejected.is_some())) {
        return s.cancel_interaction();
    }
    let typing = typing_in_progress(s);
    // The preview applied again here still draws what the tool drew.
    let by_tool = s.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.tool_preview);
    let outer = s.set_drawn_by_hand(by_tool);
    let settled = match (!s.previewing).then(|| s.interaction_preview_for_commit()).flatten() {
        Some((cmd, p)) => match s.preview(&cmd, &p) {
            Ok(v) => {
                if by_tool {
                    s.mark_pen_endpoint(&cmd);
                }
                s.note_settled_preview_warnings(&v);
                s.commit_interaction()
            }
            Err(_) => s.cancel_interaction(),
        },
        None => s.commit_interaction(),
    };
    s.set_drawn_by_hand(outer);
    settled?;
    if typing {
        s.set_tool_option("endTyping", &Value::Bool(true));
    }
    Ok(())
}

/// The document state that commands also change without an undo step: the perspective grid's view
/// options (whether it shows, Lock Grid, Lock Station Point, Snap to Grid and Show Rulers), its
/// active plane, the grid preferences, the export settings, and the current brush and symbol. Each
/// undo and redo step keeps it as the document on its other side had it
/// ([`crate::HistoryEntry::unrecorded`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Unrecorded {
    grid: vectorcraft_doc::GridPrefs,
    export_settings: serde_json::Map<String, Value>,
    brush: Option<Value>,
    symbol: Option<Value>,
    perspective: Option<([bool; 5], Plane)>,
}

impl Unrecorded {
    pub(crate) fn of(d: &Document) -> Self {
        let perspective = PerspectiveGrid::unreadable(d).is_none().then(|| {
            let g = PerspectiveGrid::current(d);
            ([g.visible, g.locked, g.lock_station, g.snap, g.rulers], g.plane)
        });
        Unrecorded {
            grid: d.grid.clone(),
            export_settings: d.export_settings.clone(),
            brush: d.unknown.get(vectorcraft_brush::CURRENT_KEY).cloned(),
            symbol: d.unknown.get(super::brushsym::CURRENT_SYMBOL).cloned(),
            perspective,
        }
    }

    /// This state after a step from `step` to `back`: a part the step did not change stays as it is,
    /// and a part it changed is as in `back`.
    pub(crate) fn moved(&self, step: &Self, back: &Self) -> Self {
        fn pick<T: Clone + PartialEq>(back: &T, step: &T, now: &T) -> T {
            if back == step { now.clone() } else { back.clone() }
        }
        Unrecorded {
            grid: pick(&back.grid, &step.grid, &self.grid),
            export_settings: pick(&back.export_settings, &step.export_settings, &self.export_settings),
            brush: pick(&back.brush, &step.brush, &self.brush),
            symbol: pick(&back.symbol, &step.symbol, &self.symbol),
            perspective: match (back.perspective, step.perspective, self.perspective) {
                (Some((back_options, back_plane)), Some((step_options, step_plane)), Some((now_options, now_plane))) => Some((
                    std::array::from_fn(|i| pick(&back_options[i], &step_options[i], &now_options[i])),
                    pick(&back_plane, &step_plane, &now_plane),
                )),
                _ => back.perspective,
            },
        }
    }

    /// This state as `d` can have it: a current brush or symbol that `d` does not hold is as in `back`,
    /// the state that comes with `d`.
    /// An unreadable grid has no view state to carry over.
    pub(crate) fn held_by(mut self, d: &Document, back: &Self) -> Self {
        if self.perspective.is_none() || back.perspective.is_none() {
            self.perspective = back.perspective;
        }
        if self.brush != back.brush && self.brush.as_ref().and_then(Value::as_str).is_some_and(|n| vectorcraft_brush::find(d, n).is_none()) {
            self.brush = back.brush.clone();
        }
        if self.symbol != back.symbol && self.symbol.as_ref().and_then(Value::as_str).is_some_and(|n| !d.symbols.iter().any(|s| s.name == n)) {
            self.symbol = back.symbol.clone();
        }
        self
    }
}

/// Undo and redo bring back `d`; `step` is that state as the document on the step's other side had
/// it. A part the step did not change (`d` has it as `step` does) stays as it is in `now`, the
/// document before the undo or redo, since it changed after the step without an undo step. A part
/// the step changed comes back with `d`. Returns that state as `d` had it.
fn keep_unrecorded(now: &Document, step: &Unrecorded, d: &mut Arc<Document>) -> Unrecorded {
    let back = Unrecorded::of(d);
    put_unrecorded(Unrecorded::of(now).moved(step, &back), d);
    back
}

/// Give `d` the state `want`. A current brush or symbol that `d` does not hold stays as `d` has it.
/// So does the point Automatic Plane Positioning holds, which is let go when the active plane of
/// `want` is not the one it holds.
pub(crate) fn put_unrecorded(want: Unrecorded, d: &mut Arc<Document>) {
    let back = Unrecorded::of(d);
    let want = want.held_by(d, &back);
    if want == back {
        return;
    }
    let m = Arc::make_mut(d);
    for (key, v) in [(vectorcraft_brush::CURRENT_KEY, &want.brush), (super::brushsym::CURRENT_SYMBOL, &want.symbol)] {
        match v {
            Some(v) => m.unknown.insert(key.into(), v.clone()),
            None => m.unknown.remove(key),
        };
    }
    if let Some((options, plane)) = want.perspective
        && want.perspective != back.perspective
    {
        let mut g = PerspectiveGrid::current(m);
        [g.visible, g.locked, g.lock_station, g.snap, g.rulers] = options;
        if g.plane != plane {
            g.plane = plane;
            g.inferred = None;
        }
        g.keep_positioning_valid();
        super::distortcmds::store_grid(m, &g);
    }
    m.grid = want.grid;
    m.export_settings = want.export_settings;
}

/// What Transform Again repeated at the history state Undo or Redo leaves, for the step they make:
/// `back`, what it repeated at the state they go to, becomes what it repeats when `follow` (General ›
/// Transform Again Follows Undo History) is on. Off, it stays as it is.
fn follow_transform_again(
    st: &mut crate::DocState,
    back: crate::history::TransformAgain,
    follow: bool,
    group_step: bool,
) -> crate::history::TransformAgain {
    let now = crate::history::TransformAgain::at(st);
    back.go_to(st, follow);
    if !group_step && st.undo_group.is_some() {
        let live = follow.then(|| st.live_transform_again());
        if let Some(group) = &mut st.undo_group {
            group.transform_again.moved(live, st.history_transform_again.clone());
        }
    }
    now
}

/// Keep what Undo (or Redo, without `undone`) of a step outside the open undo group leaves while a
/// scope that joined the group is open ([`crate::UndoGroup::moved_states`]). The step goes from `step`
/// to `back`, as [`keep_unrecorded`] takes and returns them.
fn note_moved_state(st: &mut crate::DocState, undone: bool, group_step: bool, step: &Unrecorded, back: &Unrecorded) {
    if !group_step
        && let Some(group) = &mut st.undo_group
        && !group.joined_scopes.is_empty()
    {
        for scope in &mut group.joined_scopes {
            scope.kept = scope.kept.moved(step, back).held_by(&st.doc, back);
        }
        group.moved_states.push(crate::interaction::MovedState { undone, selection: st.selection.clone() });
    }
}

/// The `transformAgainFollowsHistory` param of `edit.undo` and `edit.redo`: General › Transform
/// Again Follows Undo History when omitted, and off when an entry without it plays back.
fn follows_history(s: &Session, p: &Value, id: &str) -> Result<bool> {
    if !p.is_null() && !p.is_object() {
        return Err(bad(id, "params must be an object or null"));
    }
    switch_or(p, "transformAgainFollowsHistory", s.prefs.transform_again_follows_history && !s.replaying(), id)
}

/// Record [`follows_history`]'s value in the journal entry when it is on. Called after
/// [`settle_interaction`], whose preview would otherwise take the note.
fn note_follows_history(s: &mut Session, follow: bool) {
    if follow {
        s.note_journal("transformAgainFollowsHistory", json!(true));
    }
}

fn prune_reselect_target(st: &mut crate::DocState) {
    let Some(last) = &mut st.last_selection_cmd else { return };
    if last.target.is_some_and(|id| st.doc.node(id).is_none()) {
        last.undone_target = last.target.take();
    }
    if last.undone_target.is_some_and(|id| st.doc.node(id).is_some()) {
        last.target = last.undone_target.take();
    }
}

fn undo(s: &mut Session, p: &Value) -> Result<Value> {
    let follow = follows_history(s, p, "edit.undo")?;
    settle_interaction(s)?;
    note_follows_history(s, follow);
    let menu = s.menu.clone();
    let marks = s.gradient_marks();
    let paint = s.paint.clone();
    let appearance_item = s.active_appearance_item.clone();
    let st = s.doc_mut()?;
    let e = st.history.undo.pop().ok_or_else(|| EngineError::Other("nothing to undo".into()))?;
    s.history_steps += 1;
    let st = s.doc_mut()?;
    let (uid, restored) = (st.uid, e.gradient_marks);
    let marks = if let Some((_, after)) = &e.color_mode_paints { marks.matching_defaults(&paint, after) } else { marks };
    let group_step = st.undo_group.as_mut().is_some_and(|group| {
        let recorded = group.first.as_ref().is_some_and(|first| Arc::ptr_eq(first, &e.doc));
        if recorded {
            group.first = None;
        }
        recorded
    });
    let label = e.label.clone();
    let name = e.described();
    let costs = e.costs();
    let swatch_edits = e.swatch_edits.clone();
    let editing = st.doc.mask_edit.map(|m| m.layer);
    let editing_symbol = st.doc.symbol_edit.clone();
    let doc = std::mem::replace(&mut st.doc, e.doc);
    let was = Arc::as_ptr(&st.doc);
    let back = keep_unrecorded(&doc, &e.unrecorded, &mut st.doc);
    st.history.rebind_bookmarks(was, &st.doc);
    let selection = std::mem::replace(&mut st.selection, Arc::unwrap_or_clone(e.selection));
    st.selections = st.selections.wrapping_add(1);
    let selection = shared_selection(selection, st.history.redo.last());
    let mut turned = crate::HistoryEntry::turned(e.label, doc, selection, &st.doc, costs);
    turned.group_redo = group_step;
    turned.swatch_edits = e.swatch_edits;
    turned.named = e.named;
    turned.effect = e.effect;
    turned.subject = e.subject;
    turned.edited_after_entry = e.edited_after_entry;
    let restored_item = if e.appearance_item_changed { e.appearance_item } else { None };
    turned.appearance_item_changed = e.appearance_item_changed;
    turned.appearance_item_remaps = e.appearance_item_remaps;
    turned.appearance_item = restored_item.as_ref().map(|_| appearance_item);
    let paints = e.color_mode_paints.clone();
    turned.color_mode_paints = e.color_mode_paints;
    turned.new_art_weight = e.new_art_weight;
    turned.gradient_marks = restored.map(|step| marks.undoing(step));
    turned.transform_again = follow_transform_again(st, e.transform_again, follow, group_step);
    // Move ordinary stamps for IDs the restored allocator can give to a new object.
    let previous_next_id = turned.doc.peek_next_id();
    turned.studio_makers = vectorcraft_doc::ActionStudio::note_undone(&mut st.action_studio, st.doc.peek_next_id());
    turned.svg_source_targets = st.take_freed_svg_source_targets(previous_next_id);
    turned.recost_paints();
    st.history.push_redo(turned);
    st.trim_history();
    st.history.remember_current(&st.doc);
    st.note_history_restore(previous_next_id);
    st.revision += 1;
    st.selection.prune(&st.doc);
    prune_reselect_target(st);
    // Guides locked and slices locked or hidden since the step was made stay deselected.
    crate::deselect_hidden(&menu, &st.doc, &mut st.selection);
    st.sync_new_art();
    super::maskedit::follow_history(st, editing);
    super::symboledit::follow_history(st, editing_symbol.as_ref());
    st.leave_isolation_if_gone();
    super::globaledit::follow_history(st);
    st.drop_stale_variables_highlight();
    note_moved_state(st, true, group_step, &e.unrecorded, &back);
    let restore_gradient_row = restored_item.is_none();
    if let Some(item) = restored_item {
        s.restore_appearance_item(item);
    }
    let paint_restored = paints.is_some();
    if let Some((before, _)) = paints {
        s.paint = before;
    } else if let Some((before, after)) = e.new_art_weight {
        s.give_weight_back(before, after);
    }
    if let Some(marks) = restored {
        let after = s.paint.clone();
        s.restore_gradient_marks(uid, marks, paint_restored.then_some((&paint, &after)), restore_gradient_row);
    }
    s.deliver_swatch_changes(uid, &swatch_edits, Delivery::Undo);
    s.script_style_trail.relinked = true;
    Ok(json!({ "undone": label, "name": name }))
}

fn redo(s: &mut Session, p: &Value) -> Result<Value> {
    let follow = follows_history(s, p, "edit.redo")?;
    settle_interaction(s)?;
    note_follows_history(s, follow);
    let menu = s.menu.clone();
    let marks = s.gradient_marks();
    let paint = s.paint.clone();
    let appearance_item = s.active_appearance_item.clone();
    let st = s.doc_mut()?;
    let e = st.history.redo.pop().ok_or_else(|| EngineError::Other("nothing to redo".into()))?;
    s.history_steps += 1;
    let st = s.doc_mut()?;
    let (uid, restored) = (st.uid, e.gradient_marks);
    let marks = if let Some((before, _)) = &e.color_mode_paints { marks.matching_defaults(&paint, before) } else { marks };
    let label = e.label.clone();
    let name = e.described();
    let costs = e.costs();
    let swatch_edits = e.swatch_edits.clone();
    let editing = st.doc.mask_edit.map(|m| m.layer);
    let editing_symbol = st.doc.symbol_edit.clone();
    let doc = std::mem::replace(&mut st.doc, e.doc);
    let was = Arc::as_ptr(&st.doc);
    let back = keep_unrecorded(&doc, &e.unrecorded, &mut st.doc);
    st.history.rebind_bookmarks(was, &st.doc);
    let selection = std::mem::replace(&mut st.selection, Arc::unwrap_or_clone(e.selection));
    st.selections = st.selections.wrapping_add(1);
    let selection = shared_selection(selection, st.history.undo.last());
    let mut turned = crate::HistoryEntry::turned(e.label, doc, selection, &st.doc, costs);
    if e.group_redo
        && let Some(group) = &mut st.undo_group
    {
        group.first = Some(turned.doc.clone());
    }
    turned.swatch_edits = e.swatch_edits;
    turned.named = e.named;
    turned.effect = e.effect;
    turned.subject = e.subject;
    turned.edited_after_entry = e.edited_after_entry;
    let restored_item = if e.appearance_item_changed { e.appearance_item } else { None };
    turned.appearance_item_changed = e.appearance_item_changed;
    turned.appearance_item_remaps = e.appearance_item_remaps;
    turned.appearance_item = restored_item.as_ref().map(|_| appearance_item);
    let paints = e.color_mode_paints.clone();
    turned.color_mode_paints = e.color_mode_paints;
    turned.new_art_weight = e.new_art_weight;
    turned.gradient_marks = restored.map(|step| step.redoing(marks));
    turned.transform_again = follow_transform_again(st, e.transform_again, follow, e.group_redo);
    st.svg_source_targets.extend(e.svg_source_targets);
    vectorcraft_doc::ActionStudio::note_redone(&mut st.action_studio, &e.studio_makers, st.doc.peek_next_id());
    let previous_next_id = turned.doc.peek_next_id();
    turned.recost_paints();
    st.history.push_undo(turned);
    st.trim_history();
    st.history.remember_current(&st.doc);
    st.note_history_restore(previous_next_id);
    st.revision += 1;
    st.selection.prune(&st.doc);
    prune_reselect_target(st);
    crate::deselect_hidden(&menu, &st.doc, &mut st.selection);
    st.sync_new_art();
    super::maskedit::follow_history(st, editing);
    super::symboledit::follow_history(st, editing_symbol.as_ref());
    st.leave_isolation_if_gone();
    super::globaledit::follow_history(st);
    st.drop_stale_variables_highlight();
    note_moved_state(st, false, e.group_redo, &e.unrecorded, &back);
    let restore_gradient_row = restored_item.is_none();
    if let Some(item) = restored_item {
        s.restore_appearance_item(item);
    }
    let paint_restored = paints.is_some();
    if let Some((_, after)) = paints {
        s.paint = after;
    } else if let Some((before, after)) = e.new_art_weight {
        crate::history::turn_new_art_weight(&mut s.paint, before, after);
    }
    s.settle_new_art_patterns(true);
    if let Some(marks) = restored {
        let after = s.paint.clone();
        s.restore_gradient_marks(uid, marks, paint_restored.then_some((&paint, &after)), restore_gradient_row);
    }
    s.deliver_swatch_changes(uid, &swatch_edits, Delivery::Redo);
    s.script_style_trail.relinked = true;
    Ok(json!({ "redone": label, "name": name }))
}

/// History panel › Clear History: removes the steps after the current state and the steps before
/// it, and leaves the document as it is. Typing or a drag still in progress is first kept as a
/// step, as Undo keeps it, so it is removed with the others and its change stays in the document.
fn clear_history(s: &mut Session, _: &Value) -> Result<Value> {
    settle_interaction(s)?;
    let st = s.doc_mut()?;
    let cleared = st.history.undo.len() + st.history.redo.len();
    st.history.clear_steps();
    if let Some(last) = &mut st.last_selection_cmd {
        last.undone_target = None;
    }
    if let Some(group) = &mut st.undo_group {
        group.redo.clear();
        group.earlier_redo.clear();
        group.symbol_edit_return = Default::default();
        group.undone_target = None;
    }
    st.prune_bookmarks();
    st.revision += 1;
    Ok(json!({ "cleared": cleared }))
}

/// History panel › New Document from State: a new document with the art of a state, and without
/// the editing state that state may hold (opacity-mask or symbol editing, Puppet Warp pins, new art).
/// Its links point at the files the source finds, which may be in the source's folder away from
/// the links' paths. Later artboards in the two documents take their ids separately. A later save of the new document
/// over the file its art was read from asks first, as a save of the source does.
fn new_document_from_state(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.newDocumentFromState";
    let created = date_param(p, "created", C)?;
    // The row as the panel lists it now, with a drag in progress on show: keeping it below
    // changes the rows.
    s.put_back_interaction();
    let st = s.doc()?;
    let chosen = match super::index_opt(p, "index", C)? {
        None => None,
        Some(row) => {
            let v = &p["index"];
            let now = st.interaction.as_ref().filter(|it| it.dialog_preview && !s.previewing).map_or(&st.doc, |it| &it.doc);
            Some(st.history.state(now, row).ok_or_else(|| bad(C, format!("no history state {v}")))?.clone())
        }
    };
    settle_interaction(s)?;
    let st = s.doc()?;
    let mut doc = Document::clone(chosen.as_ref().unwrap_or(&st.doc));
    let (imported_from, import_losses, opened_by) = (st.imported_from.clone(), st.import_losses.clone(), st.opened_by.clone());
    let (also_imported_from, other_losses) = (st.also_imported_from.clone(), st.other_losses.clone());
    let base = super::links::LinkBase::of(st);
    if base.doc.is_some() {
        // Files are looked for within the asking caller's roots, else within those of the caller that opened the source.
        let roots = crate::file_access::current().or_else(|| opened_by.clone());
        crate::file_access::confine(roots.as_ref(), || super::links::with_found_paths(&mut doc, base));
    }
    // The copy's links keep their relative paths, which name places from the same file.
    let links_from = base.relative.map(str::to_string);
    // A save may have given the source's own file another format since it was opened.
    let is_own_file = st.path.as_deref().zip(links_from.as_deref()).is_some_and(|(own, from)| super::fileio::same_file(own, from));
    let links_format = if is_own_file { Some(st.format) } else { st.links_format };
    doc.drop_edit_modes();
    if doc.pattern_edit.is_some() {
        super::patterncmds::finish_edit(&mut doc, &mut vectorcraft_doc::Selection::default())?;
    }
    doc.puppet = None;
    doc.new_art.set(Arc::default());
    let retired = vectorcraft_doc::RetiredArtboardId::default();
    retired.raise(doc.retired_artboard_id.get());
    doc.retired_artboard_id = retired;
    doc.title = s.next_untitled();
    doc.metadata.created = clock_date(s, "created", created);
    doc.metadata.modified = None;
    let i = s.add_document(doc, None);
    let st = s.doc_mut()?;
    st.imported_from = imported_from;
    st.also_imported_from = also_imported_from;
    st.import_losses = import_losses;
    st.other_losses = other_losses;
    st.links_from = links_from;
    st.links_format = links_format;
    st.opened_by = st.opened_by.take().or(opened_by);
    st.mark_unsaved();
    Ok(json!({ "index": i, "title": st.title() }))
}

/// `selection` for an undo (redo) step, sharing that of `like`, the step beside it, when the same.
fn shared_selection(selection: vectorcraft_doc::Selection, like: Option<&crate::HistoryEntry>) -> Arc<vectorcraft_doc::Selection> {
    match like {
        Some(l) if *l.selection == selection && l.selection.pen_endpoint.0 == selection.pen_endpoint.0 => l.selection.clone(),
        _ => Arc::new(selection),
    }
}

/// Selected top-level objects in paint order, dropping any whose ancestor is also selected.
///
/// Refused with [`super::brushsym::part_only`] while an object of a dynamic symbol instance's art
/// is selected ([`super::brushsym::selected_part`]): only the paint commands change that object,
/// and only its solid fill and stroke, so a command that gathers the selection here leaves the
/// instance as it is. Copy copies the instance whole ([`copy_cut_targets`]).
pub(crate) fn selected_roots(s: &Session) -> Result<Vec<NodeId>> {
    refuse_symbol_part(s)?;
    Ok(selection_roots(s.doc()?))
}

/// [`selected_roots`] of one document's selection, found once for each document version and set of selected
/// objects and kept on this thread: the menus' enabled checks read it many times for one selection.
pub(crate) fn selection_roots(st: &crate::DocState) -> Vec<NodeId> {
    let at = Arc::as_ptr(&st.doc);
    ROOTS.with_borrow_mut(|kept| {
        if let Some((doc, objects, roots)) = kept.as_ref()
            && doc.as_ptr() == at
            && *objects == st.selection.objects
        {
            return roots.clone();
        }
        #[cfg(test)]
        ROOTS_FOUND.set(ROOTS_FOUND.get() + 1);
        let (ids, paths) = placed_in_paint_order(&st.doc, &st.selection.objects);
        let roots = roots_placed(&st.doc, ids, &paths, |_, _| false);
        *kept = Some((Arc::downgrade(&st.doc), st.selection.objects.clone(), roots.clone()));
        roots
    })
}

/// The selected objects and roots of the last [`selection_roots`], with the document version they belong to. It is
/// held weakly, so its address is not reused while it is kept, and an edit in place moves it.
type KeptRoots = Option<(std::sync::Weak<Document>, Vec<NodeId>, Vec<NodeId>)>;

thread_local! {
    static ROOTS: std::cell::RefCell<KeptRoots> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many times [`selection_roots`] found the roots on this thread.
    static ROOTS_FOUND: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times [`selection_roots`] has found the roots on this thread.
#[cfg(test)]
pub(crate) fn roots_found() -> u64 {
    ROOTS_FOUND.get()
}

/// [`super::brushsym::part_only`] while an object of a dynamic symbol instance's art is selected:
/// for the commands that read the selected objects without [`selected_roots`]. A command that
/// changes nothing in the document ([`Session::reading`]) reads the instance instead.
pub(crate) fn refuse_symbol_part(s: &Session) -> Result<()> {
    if !s.reading && s.doc()?.selection.symbol_part.is_some() { Err(super::brushsym::part_only()) } else { Ok(()) }
}

/// [`refuse_symbol_part`] as a command's `enabled` check: the command is dimmed, and refused with
/// [`super::brushsym::part_only`]'s message, while an object of a dynamic symbol instance's art is
/// selected.
pub(crate) fn no_symbol_part(s: &Session) -> std::result::Result<(), String> {
    if !s.reading && s.active().is_some_and(|st| st.selection.symbol_part.is_some()) { Err(super::brushsym::part_only().to_string()) } else { Ok(()) }
}

/// [`selected_roots`] for the commands that move or reshape the art (Move, Transform, Rotate…): a
/// path of a compound path selected on its own (Group Selection, or in the isolated compound path)
/// is an object of its own, so the hole of a ring moves without the ring (#2441). Paint and the
/// rest still go to the compound path, which holds the paint. Refused while an object of a symbol
/// instance's art is selected, as [`selected_roots`] is: it moves with its instance only.
pub(crate) fn selected_roots_to_transform(s: &Session) -> Result<Vec<NodeId>> {
    refuse_symbol_part(s)?;
    let st = s.doc()?;
    Ok(transform_roots(&st.doc, &st.selection))
}

/// Returns the selected transform roots in paint order, without checking for a selected symbol part.
pub(crate) fn transform_roots(doc: &Document, selection: &Selection) -> Vec<NodeId> {
    let (ids, paths) = placed_in_paint_order(doc, &selection.objects);
    roots_placed(doc, ids, &paths, |_, _| true)
}

/// Shape Pathfinder can replace selected members of a Repeater's compound boundary in place.
pub(crate) fn selected_roots_for_pathfinder(s: &Session) -> Result<Vec<NodeId>> {
    refuse_symbol_part(s)?;
    let st = s.doc()?;
    let (ids, paths) = placed_in_paint_order(&st.doc, &st.selection.objects);
    Ok(roots_placed(&st.doc, ids, &paths, |compound, member| {
        paths
            .get(&member)
            .and_then(|p| p.split_last())
            .and_then(|(_, up)| up.split_last())
            .and_then(|(_, above)| st.doc.node_at(above))
            .is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(r) if r.boundary().is_some_and(|b| b.id == compound)))
    }))
}

/// The objects of `objects` that are in `doc`, in paint order as
/// [`vectorcraft_doc::Selection::in_paint_order`] gives them, with their places in the tree. One
/// walk finds the places for both the order and [`roots_placed`].
fn placed_in_paint_order(doc: &Document, objects: &[NodeId]) -> (Vec<NodeId>, IdMap<Vec<usize>>) {
    let paths = doc.index_paths(objects.iter().copied());
    let mut ids: Vec<NodeId> = objects.iter().copied().filter(|id| paths.contains_key(id)).collect();
    ids.sort_by(|a, b| paths.get(a).cmp(&paths.get(b)));
    (ids, paths)
}

/// [`selected_roots`] for the selected objects inside the isolated object `root`
/// ([`super::inside_isolation`]): `root` itself and objects outside it are left out before the
/// objects held by another selected object are dropped. A selected path of a compound path stands
/// for its compound unless the compound is `root` or `members` is set (as in
/// [`selected_roots_to_transform`]). Refused while an object of a symbol instance's art is
/// selected, as [`selected_roots`] is.
pub(crate) fn selected_roots_inside(s: &Session, root: NodeId, members: bool) -> Result<Vec<NodeId>> {
    refuse_symbol_part(s)?;
    let st = s.doc()?;
    let (ids, paths) = placed_in_paint_order(&st.doc, &st.selection.objects);
    let ids = ids.into_iter().filter(|id| super::inside_isolation(&st.doc, root, *id)).collect();
    Ok(roots_placed(&st.doc, ids, &paths, |compound, _| members || compound == root))
}

/// The top-level objects among the `ids` that are in `doc`, in paint order whatever the order they
/// are listed in: compound-path members stand for their compound, and ids whose ancestor is also
/// listed, and layers, are dropped.
pub(crate) fn roots_in_paint_order(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let (ids, paths) = placed_in_paint_order(doc, ids);
    roots_placed(doc, ids, &paths, |_, _| false)
}

/// The error for object `id`, named in the ids of `cmd`, which edits only objects that are visible, unlocked and not on
/// a locked artboard ([`Document::is_editable`]).
pub(crate) fn not_editable(cmd: &str, id: NodeId) -> EngineError {
    bad(cmd, format!("object {} is hidden or locked, or on a locked artboard", id.0))
}

/// An error ([`not_editable`]) when one of `ids`, which a caller names for `cmd`, is in `doc` and can't be edited.
pub(crate) fn check_editable(doc: &Document, ids: &[NodeId], cmd: &str) -> Result<()> {
    let editable = doc.editable();
    match ids.iter().find(|id| doc.node(**id).is_some() && !editable(**id)) {
        Some(id) => Err(not_editable(cmd, *id)),
        None => Ok(()),
    }
}

/// [`check_editable`] of `targets`, the objects `cmd` acts on, when its params `p` name objects. Objects taken from the
/// selection are not checked.
pub(crate) fn check_named_editable(s: &Session, p: &Value, targets: &[NodeId], cmd: &str) -> Result<()> {
    if super::named_ids(p)?.is_some() { check_editable(&s.doc()?.doc, targets, cmd) } else { Ok(()) }
}

/// [`roots_in_paint_order`] of the objects that a caller names in `ids` for `cmd`, a command that takes them out of
/// their places to make a new object: an error when one of them can't be edited. An object listed with one that holds it
/// is not checked, since it goes along with that one. Layers are not objects, so an object listed with its layer is
/// checked.
pub(crate) fn editable_roots(doc: &Document, ids: &[NodeId], cmd: &str) -> Result<Vec<NodeId>> {
    let objects = ids.iter().copied().filter(|id| doc.node(*id).is_some_and(|n| !n.is_layer())).collect();
    check_editable(doc, &outermost(doc, objects), cmd)?;
    Ok(roots_in_paint_order(doc, ids))
}

/// The top-level objects among `ids`, which are in paint order with their places in `doc`'s tree in
/// `paths` ([`placed_in_paint_order`]), as [`roots_in_paint_order`] gives them. A compound path's
/// member listed stays itself when `keep_member` holds for the compound's id and the member's.
fn roots_placed(doc: &Document, ids: Vec<NodeId>, paths: &IdMap<Vec<usize>>, keep_member: impl Fn(NodeId, NodeId) -> bool) -> Vec<NodeId> {
    without_inner(doc, compounds_placed(doc, ids, paths, keep_member))
        .filter(|(_, path)| path.as_deref().and_then(|p| doc.node_at(p)).is_some_and(|n| !n.is_layer()))
        .map(|(id, _)| id)
        .collect()
}

/// The objects and layers of `ids` that are in `doc`, each once, in paint order, less those whose
/// ancestor is also listed. A compound path's member stands for its compound, as in
/// [`roots_in_paint_order`], which drops the layers.
pub(crate) fn outermost_in_paint_order(doc: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let (ids, paths) = placed_in_paint_order(doc, ids);
    without_inner(doc, compounds_placed(doc, ids, &paths, |_, _| false)).map(|(id, _)| id).collect()
}

/// `ids` with their places among `paths`, less an id that repeats the one before it. A compound
/// path's member is its compound unless `keep_member` holds for the compound's id and the member's.
fn compounds_placed(
    doc: &Document,
    ids: Vec<NodeId>,
    paths: &IdMap<Vec<usize>>,
    keep_member: impl Fn(NodeId, NodeId) -> bool,
) -> Vec<(NodeId, Option<Vec<usize>>)> {
    // A compound-path member acts as its compound (compounds are one object).
    let mut sel: Vec<(NodeId, Option<Vec<usize>>)> = ids
        .into_iter()
        .map(|id| {
            let path = paths.get(&id);
            let parent = path.and_then(|p| p.split_last()).map(|(_, up)| up).filter(|up| !up.is_empty());
            match parent.and_then(|up| doc.node_at(up).map(|n| (up, n))) {
                Some((up, n)) if matches!(n.kind, vectorcraft_doc::NodeKind::Compound { .. }) && !keep_member(n.id, id) => (n.id, Some(up.to_vec())),
                _ => (id, path.cloned()),
            }
        })
        .collect();
    sel.dedup_by_key(|(id, _)| *id);
    sel
}

/// `ids` in the order given, less those whose ancestor is also listed: an object listed with a
/// group that holds it is dropped, as [`roots_in_paint_order`] drops it from a selection. Nothing
/// else is dropped or replaced: unlike `roots_in_paint_order`, it keeps layers, ids that aren't in
/// the document and compound-path members.
pub(crate) fn outermost(doc: &Document, ids: Vec<NodeId>) -> Vec<NodeId> {
    let paths = doc.index_paths(ids.iter().copied());
    let placed = ids.into_iter().map(|id| (id, paths.get(&id).cloned())).collect();
    without_inner(doc, placed).map(|(id, _)| id).collect()
}

/// [`outermost`] with an id listed more than once kept only where it is first listed, for commands
/// that change each object in place.
pub(crate) fn outermost_once(doc: &Document, ids: Vec<NodeId>) -> Vec<NodeId> {
    let mut seen = std::collections::HashSet::new();
    outermost(doc, ids).into_iter().filter(|id| seen.insert(*id)).collect()
}

/// The entries of `placed` (ids with their index paths) whose id has no ancestor among its ids.
fn without_inner(doc: &Document, placed: Vec<(NodeId, Option<Vec<usize>>)>) -> impl Iterator<Item = (NodeId, Option<Vec<usize>>)> + '_ {
    let listed: IdSet = placed.iter().map(|(id, _)| *id).collect();
    placed.into_iter().filter(move |(_, path)| {
        let anc = path.as_deref().and_then(|p| doc.ancestry_at(p)).unwrap_or_default();
        !anc[..anc.len().saturating_sub(1)].iter().any(|a| listed.contains(a))
    })
}

/// The direct-selection flag and resolved root nodes for Copy and Cut operations. A compound-path
/// member selected on its own (whole, with Direct or Group Selection, or by some of its anchors or
/// segments) is taken as itself, so Copy copies it as an ordinary path and Cut removes it alone. The
/// compound is taken whole when it is selected, or when every one of its members is selected whole
/// outside isolation mode; in an isolated compound every member is taken as itself.
fn copy_cut_targets(s: &Session) -> Result<(bool, Vec<NodeId>)> {
    let st = s.doc()?;
    // The Pen and the Curvature tool leave the anchor they placed or edited selected: Copy takes
    // the whole path then (#2122), unless a selection tool Cmd lent them picked the anchors (#6123).
    let picked = s.lent_selection.as_ref().is_some_and(|(uid, sel)| *uid == st.uid && *sel == st.selection);
    let in_drawing_tool = matches!(s.tool_id(), "pen" | "curvature") && !picked;
    let direct = !in_drawing_tool && (!st.selection.anchors.is_empty() || !st.selection.segments.is_empty());
    // A member counts as selected whole when Copy would take it unchanged: no anchors or segments
    // of it are picked, the picked ones cover every segment, or a drawing tool's own anchor is
    // all that is picked.
    Ok((direct, copied_roots(st, &st.selection.objects, |m| !direct || super::clipboard::copied_whole(m, &st.selection))))
}

/// The nodes a Copy of `ids` takes, in paint order. A compound-path member stays itself unless every member of its
/// compound is in `ids` and `whole`; in an isolated compound every member does.
fn copied_roots(st: &DocState, ids: &[NodeId], whole: impl Fn(&Node) -> bool) -> Vec<NodeId> {
    let in_isolated_compound = st.isolation.is_some_and(|iso| st.doc.node(iso).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })));
    let listed: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
    // Worked out once per compound: every listed member asks about its compound.
    let checked = std::cell::RefCell::new(std::collections::HashMap::new());
    let all_members_whole = |compound: NodeId| {
        *checked.borrow_mut().entry(compound).or_insert_with(|| {
            let members = st.doc.node(compound).and_then(|n| n.children());
            members.is_some_and(|members| !members.is_empty() && members.iter().all(|m| listed.contains(&m.id) && whole(m)))
        })
    };
    let (ids, paths) = placed_in_paint_order(&st.doc, ids);
    roots_placed(&st.doc, ids, &paths, |compound, _member| in_isolated_compound || !all_members_whole(compound))
}

/// Copy or Cut takes artboards: the Artboard tool is chosen, or the journal recorded the artboards
/// it took then.
fn takes_artboards(s: &Session, p: &Value) -> bool {
    s.tool_id() == "artboard" || p.get("selectedArtboards").is_some()
}

/// Copy or Cut of artboards: `selectedArtboards`, `art` and `lockedAndHidden` of `p`, or their
/// defaults from the Artboard tool, which the journal entry records.
fn copy_artboards(s: &mut Session, p: &Value, cut: bool) -> Result<Value> {
    let given: serde_json::Map<String, Value> =
        ["selectedArtboards", "art", "lockedAndHidden"].into_iter().filter_map(|key| p.get(key).map(|v| (key.to_string(), v.clone()))).collect();
    let given = Value::Object(given);
    super::panelcmds::boards_and_art_noted(s, &given, if cut { "edit.cut" } else { "edit.copy" })?;
    super::panelcmds::artboard_copy(s, &given, cut)
}

fn clipboard_node_on_artboard(node: &Node, doc: &Document, symbols: &SymbolBoxes<'_>) -> bool {
    if matches!(node.kind, NodeKind::Group { clip: false, .. }) && node.appearance.items.is_empty() && node.appearance.effects.is_empty() {
        return node.editing_children().iter().any(|child| clipboard_node_on_artboard(child, doc, symbols));
    }
    node.visual_bounds_with(symbols).is_some_and(|bounds| doc.artboard_for_bounds(bounds).is_some())
}

/// Pasteboard art of `doc` in `clip` keeps its document coordinates in an in-place paste. A plain group's combined
/// bounds can straddle an artboard even when all of its members are on the pasteboard. Objects that share too large an
/// opacity mask ([`Clipboard::check_document_masks`]) are measured with the fonts of `doc`.
fn keep_pasteboard_place(clip: &mut Clipboard, doc: &Document) {
    if clip.nodes.is_empty() || clip.source_artboard.is_none() {
        return;
    }
    let copied = (!doc.unresolved_fonts.is_empty() && clip.check_document_masks().is_ok()).then(|| clip.measuring_document());
    let symbols = copied.as_ref().unwrap_or(doc).symbol_boxes();
    if !clip.nodes.iter().any(|node| clipboard_node_on_artboard(node, doc, &symbols)) {
        clip.source_artboard = None;
    }
}

fn copy(s: &mut Session, p: &Value) -> Result<Value> {
    switch_or(p, "art", false, "edit.copy")?;
    // The Artboard tool copies its artboard (and the art on it).
    if takes_artboards(s, p) {
        return copy_artboards(s, p, false);
    }
    copy_objects(s, p, false)
}

/// Put the selected objects and ruler guides on the clipboard. For a `cut`, an error that leaves the
/// clipboard as it was when a paste would refuse the objects ([`Clipboard::check_mask_copies`]).
fn copy_objects(s: &mut Session, p: &Value, cut: bool) -> Result<Value> {
    // With an object of a dynamic symbol instance's art selected, the instance is copied.
    let (direct, targets) = copy_cut_targets(s)?;
    let st = s.doc()?;
    // Selected ruler guides come along (#3226), as canvas guides: their layer and artboard stay
    // behind.
    let guides: Vec<vectorcraft_doc::Guide> = st
        .selection
        .guides
        .iter()
        .filter_map(|i| st.doc.ruler_guide(*i))
        .map(|g| vectorcraft_doc::Guide { layer: None, artboard: None, id: None, ..g })
        .collect();
    let roots = if st.selection.is_empty() && !guides.is_empty() { vec![] } else { targets };
    let mut clip = Clipboard::copy(st, &roots, direct);
    // Direct-selected anchors or segments that make no segment: nothing to copy, so the
    // clipboard keeps what it held.
    if direct && clip.nodes.is_empty() {
        return Ok(json!({ "copied": 0 }));
    }
    // Guides alone: the artboard the first one belongs to, or crosses, is where in-place pastes
    // measure from, as the objects' artboard is.
    if clip.nodes.is_empty()
        && let Some(g) = st.selection.guides.first().and_then(|i| st.doc.ruler_guide(*i))
    {
        // A guide crosses an artboard when the artboard's corners are not all on one side of it.
        let crosses = |r: craft_geom::Rect| {
            let offsets = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1), (r.x1, r.y1)].map(|(x, y)| g.offset(Point::new(x, y)));
            offsets.iter().any(|o| *o <= 0.0) && offsets.iter().any(|o| *o >= 0.0)
        };
        let board =
            g.artboard.and_then(|id| st.doc.artboards.iter().find(|a| a.id == id)).or_else(|| st.doc.artboards.iter().find(|a| crosses(a.rect)));
        clip.source_artboard = board.map(|a| a.rect);
    }
    if let Some(value) = p.get("artboard") {
        let board = value
            .as_u64()
            .and_then(|v| st.doc.artboards.get(index(v)))
            .ok_or_else(|| bad("edit.copy", "`artboard` must be the index of an artboard of the document"))?;
        clip.source_artboard = Some(board.rect);
    }
    keep_pasteboard_place(&mut clip, &st.doc);
    clip.guides = guides;
    if cut {
        clip.check_mask_copies(1)?;
    }
    s.clipboard = clip;
    s.note_copy();
    Ok(json!({ "copied": s.clipboard.nodes.len(), "guides": s.clipboard.guides.len() }))
}

fn cut(s: &mut Session, p: &Value) -> Result<Value> {
    switch_or(p, "art", false, "edit.cut")?;
    if takes_artboards(s, p) {
        return copy_artboards(s, p, true);
    }
    refuse_symbol_part(s)?;
    // Ruler guides selected on their own: Copy takes them, Clear removes them.
    if s.doc()?.selection.is_empty() {
        copy_objects(s, p, true)?;
        return clear(s, &json!({}));
    }
    // Cut removes the same objects Copy takes: a compound member selected on its own, or the
    // whole compound when it is selected or every member is selected whole.
    let (direct, roots) = copy_cut_targets(s)?;
    let res = copy_objects(s, p, true)?;
    if res.get("copied").and_then(Value::as_u64) == Some(0) {
        return Ok(res);
    }
    // The selected ruler guides it copied go with the objects, in the same undo step (#3226).
    if !direct { clear(s, &json!({ "ids": roots, "guides": true })) } else { cut_direct_selection(s, &roots) }
}

/// Remove the geometry copied by a direct-selection Cut, including selected guides in one edit.
/// Select every surviving piece while retaining intentional compound-path structure.
/// `roots` contains the copied targets: whole-object roots are removed in full, while partial paths
/// lose only the copied geometry. An exhausted partial path is removed, along with its compound
/// parent if now empty; a compound left with one member stays a compound path, as after Clear;
/// layers remain. Removed and replaced roots go through one [`super::pathops::Beside`], which
/// rebuilds each parent's children once when the roots are separate. Returns JSON `null` on
/// success, replacing direct-selection references with surviving object IDs.
fn cut_direct_selection(s: &mut Session, roots: &[NodeId]) -> Result<Value> {
    let st = s.doc()?;
    let sel = st.selection.clone();
    s.edit("Cut", |d, selection| {
        // The selected ruler guides were copied too (#3226): they go in the same undo step.
        let gone = selection.guides.clone();
        d.retain_guides(selection, |g| !g.id.is_some_and(|id| gone.contains(&id)));
        // The compound paths that hold a root; one left with no members goes too.
        let compounds: BTreeSet<NodeId> = roots
            .iter()
            .filter_map(|id| d.parent_of(*id).filter(|p| matches!(d.node(*p).map(|n| &n.kind), Some(NodeKind::Compound { .. }))))
            .collect();
        let mut survivors = vec![];
        let mut pieces = super::pathops::Beside::replacing(d, roots);
        for id in roots {
            let Some(node) = d.node(*id) else { continue };
            let has_direct = sel.anchors.contains_key(id) || sel.segments.contains_key(id);
            if !has_direct || node.path_data().is_none() {
                pieces.put(d, *id, vec![])?;
                continue;
            }
            let original = super::path::deletion_source(d, *id)?;

            let seg_refs = sel.segments.get(id);
            let anchor_refs = sel.anchors.get(id);
            let mut subpaths = Vec::new();
            let owned = std::mem::take(&mut super::path::path_mut(d, *id)?.subpaths);
            for (si, sp) in owned.into_iter().enumerate() {
                let cuts = super::clipboard::subpath_selected_segments(&sp, si, seg_refs, anchor_refs);
                if cuts.is_empty() {
                    subpaths.push(sp);
                } else if seg_refs.is_some_and(|segments| !segments.is_empty()) {
                    subpaths.extend(super::path::without_segments(sp, &cuts));
                } else {
                    // Picked anchors leave the path with their connections, as Clear removes them.
                    let gone: BTreeSet<usize> = anchor_refs.into_iter().flat_map(|refs| super::path::subpath_refs(refs, si)).collect();
                    subpaths.extend(super::path::without_anchors(sp, &gone));
                }
            }
            subpaths.retain(|sp| sp.anchors.len() >= 2);
            if subpaths.is_empty() {
                pieces.put(d, *id, vec![])?;
            } else {
                survivors.extend(super::path::replace_deleted_pieces(d, &mut pieces, original, subpaths)?);
            }
        }
        pieces.finish(d)?;
        let emptied: Vec<NodeId> = compounds.into_iter().filter(|p| d.node(*p).is_some_and(|n| n.children().is_some_and(|c| c.is_empty()))).collect();
        super::pathops::remove_each(d, &emptied)?;
        selection.set(survivors);
        selection.anchors.clear();
        selection.segments.clear();
        Ok(())
    })?;
    ok()
}

pub(super) fn clipped_ancestors(d: &Document, ids: impl IntoIterator<Item = NodeId>) -> BTreeSet<NodeId> {
    ids.into_iter().flat_map(|id| d.ancestry(id).unwrap_or_default()).filter(|id| d.node(*id).is_some_and(Node::clips)).collect()
}

pub(crate) fn has_remaining_clip_art(n: &Node, removed: &impl Fn(NodeId) -> bool) -> bool {
    !removed(n.id) && !n.is_ruler_guide() && (!n.is_layer() || n.children().into_iter().flatten().any(|child| has_remaining_clip_art(child, removed)))
}

pub(super) fn release_empty_clips(d: &mut Document, ids: BTreeSet<NodeId>) {
    for id in ids {
        if d.node(id).and_then(Node::children).is_some_and(|children| !children.iter().any(|child| has_remaining_clip_art(child, &|_| false))) {
            super::object::release_clip(d, id);
        }
    }
}

/// A gradient mesh or an envelope and its points to remove, by number
/// ([`EditPoints`]).
pub(super) type PointPicks = (NodeId, BTreeSet<usize>);

/// A proper selected ancestor that Clear deletes with its contents.
fn inside_selected_object(st: &crate::doc_state::DocState, id: NodeId) -> bool {
    st.doc
        .ancestry(id)
        .unwrap_or_default()
        .iter()
        .rev()
        .skip(1)
        .any(|a| st.selection.objects.contains(a) && st.doc.node(*a).is_some_and(|n| !n.is_layer()))
}

/// The points of gradient meshes and envelopes that Clear removes, leaving the objects: its
/// `meshPoints` or legacy outline `points`, else those picked on selected, editable objects. An object with
/// every point picked is not among them, so Clear deletes it whole. When any selected object has
/// such points, those to remove (an empty list if none) are noted in the journal, so a replay
/// removes the same points regardless of the active point selection. A saved step without either list
/// deletes the selected objects whole, regardless of the active tool's picks.
fn point_picks(s: &mut Session, p: &Value) -> Result<Vec<PointPicks>> {
    let (outline_points, mesh_points) = (super::given(p, "points"), super::given(p, "meshPoints"));
    if outline_points.is_some() && mesh_points.is_some() {
        return Err(bad("edit.clear", "use either `points` or `meshPoints`"));
    }
    if let Some(points) = outline_points.or(mesh_points) {
        let picks = super::live::mesh_point_items(&json!({"items": points}), "edit.clear")?;
        if picks.iter().any(|(_, v)| v.is_empty()) {
            return Err(bad("edit.clear", "`points` names an object without a point"));
        }
        let st = s.doc()?;
        if outline_points.is_some() && picks.iter().any(|(id, _)| st.doc.node(*id).is_some_and(|n| !super::live::is_top_object(n))) {
            return Err(bad("edit.clear", "`points` requires top object envelope anchors"));
        }
        if picks.iter().any(|(id, _)| st.doc.node(*id).is_some_and(EditPoints::may_be_on) && !st.doc.is_editable(*id)) {
            return Err(bad("edit.clear", "the object is hidden or locked"));
        }
        if picks.iter().any(|(id, _)| inside_selected_object(st, *id)) {
            return Err(bad("edit.clear", "`points` names an object inside a selected object"));
        }
        return Ok(picks);
    }
    if s.replaying() {
        return Ok(vec![]);
    }
    let (st, picked) = (s.doc()?, s.tool_held_mesh_points());
    let mut has_points = false;
    let mut has_grid = false;
    let mut picks: Vec<PointPicks> = vec![];
    for id in st.selection.objects.iter().copied() {
        let Some(n) = st.doc.node(id).filter(|n| EditPoints::may_be_on(n)) else { continue };
        has_points = true;
        has_grid |= !super::live::is_top_object(n);
        let Some(picked) = picked.filter(|v| v.range((id, 0)..=(id, usize::MAX)).next().is_some()) else { continue };
        let count = EditPoints::of(n).map(|points| points.count()).ok_or_else(|| bad("edit.clear", "the object's points cannot be edited"))?;
        let points: BTreeSet<usize> = picked.range((id, 0)..=(id, usize::MAX)).map(|(_, i)| *i).collect();
        if points.last().is_some_and(|i| *i >= count) {
            return Err(bad("edit.clear", "index out of range"));
        }
        if !points.is_empty() && points.len() < count && st.doc.is_editable(id) && !inside_selected_object(st, id) {
            picks.push((id, points));
        }
    }
    if has_points {
        let items: Vec<Value> = picks.iter().map(|(id, v)| json!({"id": id.0, "points": v})).collect();
        s.note_journal(if has_grid { "meshPoints" } else { "points" }, Value::Array(items));
    }
    Ok(picks)
}

/// Remove the points `picks` names from their gradient meshes and envelopes.
pub(super) fn remove_point_picks(d: &mut Document, picks: &[PointPicks]) -> Result<()> {
    for (id, points) in picks {
        super::live::remove_mesh_points(d, *id, points, "edit.clear")?;
    }
    Ok(())
}

/// Delete objects or the selection, or the points picked on a gradient mesh or an envelope.
fn clear(s: &mut Session, p: &Value) -> Result<Value> {
    let has_ids = p.get("ids").is_some();
    if has_ids && super::given(p, "points").is_some() {
        return Err(bad("edit.clear", "`points` goes without `ids`"));
    }
    if has_ids && super::given(p, "meshPoints").is_some() {
        return Err(bad("edit.clear", "`meshPoints` goes without `ids`"));
    }
    let picks = if has_ids { vec![] } else { point_picks(s, p)? };
    clear_with(s, p, &picks)
}

/// [`clear`], removing the points `picks` names instead of their objects, which stay selected.
fn clear_with(s: &mut Session, p: &Value, picks: &[PointPicks]) -> Result<Value> {
    let guides = switch_or(p, "guides", false, "edit.clear")?;
    let keep_empty = switch_or(p, "keepEmpty", false, "edit.clear")?;
    switch_or(p, "keepJoined", false, "edit.clear")?;
    let explicit = if p.get("ids").is_some() { Some(checked_ids_param(s, p, "ids", "edit.clear")?) } else { None };
    // An object of a symbol instance's art can't be removed from the instance alone.
    if explicit.is_none() && s.doc()?.selection.symbol_part.is_some() {
        return Err(super::brushsym::part_only());
    }
    // Direct-selected anchors or segments: remove those, and any objects selected whole with them.
    if explicit.is_none() && (!s.doc()?.selection.anchors.is_empty() || !s.doc()?.selection.segments.is_empty()) {
        let keep_joined = keeps_paths_joined(s, p)?;
        return super::path::delete_anchors_joined(s, p, keep_joined, picks);
    }
    // Selected ruler guides (selected on their own).
    if explicit.is_none() && picks.is_empty() && s.doc()?.selection.is_empty() {
        return super::docmenu::guide_remove(s, &json!({}));
    }
    let st = s.doc()?;
    // Guides selected with the art go with it (not when ids are given, unless `guides` says so:
    // Cut, which names the objects it copied).
    let with_guides = explicit.is_none() || guides;
    let is_explicit = explicit.is_some();
    let targets = explicit.unwrap_or_else(|| st.selection.in_paint_order(&st.doc));
    // Keep the selected ids themselves, without promoting compound members. Delete a selected
    // ancestor just once; its selected descendants leave with it. Layers themselves are kept.
    let reshaped = |id: NodeId| picks.iter().any(|(o, _)| *o == id);
    let targets: BTreeSet<_> = targets.into_iter().filter(|id| !reshaped(*id) && st.doc.node(*id).is_some_and(|n| !n.is_layer())).collect();
    let ids: Vec<_> = targets
        .iter()
        .copied()
        .filter(|id| !st.doc.ancestry(*id).unwrap_or_default().iter().rev().skip(1).any(|ancestor| targets.contains(ancestor)))
        .collect();
    if ids.is_empty() && picks.is_empty() {
        return ok();
    }
    // The rest of an outline in a turned blend key stays where it is drawn.
    super::oncanvas::holding(s, picks.iter().map(|(id, _)| *id), |s| {
        s.edit("Clear", |d, sel| {
            remove_point_picks(d, picks)?;
            remove_objects(d, &ids, keep_empty)?;
            if with_guides {
                let gone = sel.guides.clone();
                d.retain_guides(sel, |g| !g.id.is_some_and(|id| gone.contains(&id)));
            }
            if is_explicit {
                sel.remove_all(ids.iter().copied());
                sel.prune(d);
            } else {
                sel.clear();
                sel.objects.extend(picks.iter().map(|(id, _)| *id).filter(|id| d.node(*id).is_some()));
            }
            Ok(())
        })
    })?;
    ok()
}

/// Remove the objects `ids`, none of them inside another, from `d`. A clipping mask left without its clipping path is
/// released. The compound paths left without members ([`emptied_compounds`]) are removed too, unless `keep_empty`.
pub(super) fn remove_objects(d: &mut Document, ids: &[NodeId], keep_empty: bool) -> Result<()> {
    let clipped = clipped_ancestors(d, ids.iter().copied());
    let emptied = if keep_empty { Vec::new() } else { emptied_compounds(d, ids) };
    // A compound path inside another emptied one leaves with it.
    let outer: Vec<NodeId> = emptied
        .iter()
        .copied()
        .filter(|p| !d.ancestry(*p).unwrap_or_default().iter().rev().skip(1).any(|a| emptied.binary_search(a).is_ok()))
        .collect();
    d.remove_many(ids)?;
    d.remove_many(&outer)?;
    release_empty_clips(d, clipped);
    Ok(())
}

/// The compound paths that deleting the objects `ids` together leaves with no members, sorted by
/// id: a compound path counts when each of its members is deleted or is such a compound path, so
/// a compound path holding only an emptied inner one is emptied too.
fn emptied_compounds(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    let mut gone: BTreeSet<NodeId> = ids.iter().copied().collect();
    let mut emptied = BTreeSet::new();
    loop {
        let parents: BTreeSet<NodeId> = gone.iter().filter_map(|i| d.parent_of(*i)).filter(|p| !gone.contains(p)).collect();
        let found: BTreeSet<NodeId> = parents
            .into_iter()
            .filter(|p| d.node(*p).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })))
            .filter(|p| d.children(Some(*p)).is_some_and(|k| k.iter().all(|n| gone.contains(&n.id))))
            .collect();
        if found.is_empty() {
            return emptied.into_iter().collect();
        }
        gone.extend(found.iter().copied());
        emptied.extend(found);
    }
}

/// Does Clear remove direct-selected anchors without opening their paths (`keepJoined` param, else
/// General › Delete Removes Anchor Points and Keeps Paths Joined)? Noted in the journal, so a
/// replay removes them the same way whatever the preference is at the time. A saved step without `keepJoined`
/// was recorded before the preference existed, so it opens the paths as it did then.
fn keeps_paths_joined(s: &mut Session, p: &Value) -> Result<bool> {
    let default = s.prefs.delete_keeps_paths_joined && !s.replaying();
    let on = switch_or(p, "keepJoined", default, "edit.clear")?;
    s.note_journal("keepJoined", json!(on));
    Ok(on)
}

/// Document ids scope node ids: two tabs may contain objects with the same node id.
fn drop_selection(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "edit.dropSelection";
    u64_req(p, "sourceDocument", CMD)?;
    let point = |key: &str| finite_numbers::<2>(&p[key]).ok_or_else(|| bad(CMD, format!("{key} must be [x, y] with finite coordinates")));
    let grab = point("grab")?;
    let at = point("at")?;
    let profile = super::colormgmt::PasteProfile::param(p, CMD)?;
    let clip = drop_clip(s, p, CMD)?;
    clip.check_paste_masks(s.doc()?, 1)?;
    let bounds = clip.bounds().ok_or_else(|| bad(CMD, "the art has no bounds"))?;
    let center = bounds.center() + Vec2::new(at[0] - grab[0], at[1] - grab[1]);
    if !center.x.is_finite() || !center.y.is_finite() {
        return Err(bad(CMD, "result would exceed the canvas (coordinates out of range)"));
    }
    // A drop preserves the source colours even when the flyer has same-named swatches.
    let choices = SwatchChoices::parse(PasteMode::Drag.label(), &json!({"swatchConflict": "add"}))?;
    // Colors from another profile keep their numbers or convert, as `profileMismatch` says, else as
    // the policies say.
    let st = s.doc()?;
    let (converted, report) = super::colormgmt::paste_profiles(&clip, &st.doc, profile, true, clip.source_doc == Some(st.uid));
    // The art moves as the pointer did, also when the document's fonts, symbols or designs give it
    // another size.
    let mut r = paste_clip(s, &json!({"dx": at[0] - grab[0], "dy": at[1] - grab[1]}), PasteMode::Drag, converted.as_ref().unwrap_or(&clip), &choices);
    if let Ok(v) = &mut r {
        report_paste_profiles(v, report);
    }
    r
}

/// The objects `ids` of the open document `sourceDocument` that `edit.dropSelection` drops, copied
/// as a clipboard is, each once and stacked as in that document, whatever order `ids` has (errors
/// name command `cmd`). A compound path's members are taken as a Copy of them takes them ([`copied_roots`]).
pub(crate) fn drop_clip(s: &Session, p: &Value, cmd: &str) -> Result<Clipboard> {
    let uid = u64_req(p, "sourceDocument", cmd)?;
    let source = s.documents().iter().find(|d| d.uid == uid).ok_or_else(|| bad(cmd, "that document is no longer open"))?;
    let key = "ids";
    let values = p[key].as_array().ok_or_else(|| bad(cmd, format!("{key} must be an array of non-negative integer object ids")))?;
    if values.is_empty() || values.len() > 10000 {
        return Err(bad(cmd, "ids must contain 1–10000 object ids"));
    }
    let ids = values
        .iter()
        .map(|value| value.as_u64().map(NodeId).ok_or_else(|| bad(cmd, format!("invalid object id {value}: expected a non-negative integer"))))
        .collect::<Result<Vec<_>>>()?;
    all_in(source, &ids)?;
    Ok(Clipboard::copy(source, &copied_roots(source, &ids, |_| true), false))
}

/// Refuses `ids` when one of them is not in `source`'s document. Node ids are local to a document.
fn all_in(source: &DocState, ids: &[NodeId]) -> Result<()> {
    // Validate the entire batch in one walk.
    let paths = source.doc.index_paths(ids.iter().copied());
    ids.iter().find(|id| !paths.contains_key(id)).map_or(Ok(()), |id| Err(EngineError::NoNode(*id)))
}

impl Session {
    /// The objects `ids` of the open document `document` (its uid) as a Copy of them takes them, for a drag into
    /// another app. The clipboard, the selection and the document stay as they are.
    pub fn drag_clip(&self, document: u64, ids: &[NodeId]) -> Result<Clipboard> {
        let source =
            self.documents().iter().find(|d| d.uid == document).ok_or_else(|| EngineError::Other("that document is no longer open".into()))?;
        all_in(source, ids)?;
        let mut clip = Clipboard::copy(source, &copied_roots(source, ids, |_| true), false);
        if clip.nodes.is_empty() {
            return Err(EngineError::Other("there is no object to drag".into()));
        }
        keep_pasteboard_place(&mut clip, &source.doc);
        Ok(clip)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PasteMode {
    Offset,
    Front,
    Back,
    InPlace,
    AllArtboards,
    /// A graphic from the Libraries panel: centred where it is placed, as Paste centres.
    Library,
    Drag,
}

impl PasteMode {
    /// Return the user-visible action label for this insertion mode.
    fn label(self) -> &'static str {
        match self {
            PasteMode::Front => "Paste in Front",
            PasteMode::Back => "Paste in Back",
            PasteMode::InPlace => "Paste in Place",
            PasteMode::AllArtboards => "Paste on All Artboards",
            PasteMode::Offset => "Paste",
            PasteMode::Library => "Place from Library",
            PasteMode::Drag => "Drop Artwork",
        }
    }
}

fn paste(s: &mut Session, p: &Value, mode: PasteMode) -> Result<Value> {
    let choices = SwatchChoices::parse(mode.label(), p)?;
    if mode == PasteMode::Offset {
        check_numbers(p, &["dx", "dy"], "edit.paste")?;
    }
    let profile = super::colormgmt::PasteProfile::param(p, mode.label())?;
    // Before the colors are converted, which copies each object's mask. `paste_clip` counts every
    // artboard it pastes on.
    match s.doc() {
        Ok(st) => s.clipboard.check_paste_masks(st, 1)?,
        Err(_) => s.clipboard.check_mask_copies(1)?,
    }
    // Taken out of the session for the edit (and put back whatever happens).
    let clip = std::mem::take(&mut s.clipboard);
    // A bitmap another app copied follows Color Settings' policies in the document it goes into.
    let (followed, notes) = match s.doc().map(|st| clip.with_policies_of(&st.doc)) {
        Ok(Ok(followed)) => followed,
        Ok(Err(e)) => {
            s.clipboard = clip;
            return Err(e);
        }
        Err(_) => (None, vec![]),
    };
    let pasted = followed.as_ref().unwrap_or(&clip);
    // Colors copied from a document with other profiles keep their numbers or convert
    // (Edit › Color Settings' policies, or `profileMismatch`). Paste on All Artboards leaves the
    // copied artboards, and so their backgrounds, behind.
    let (converted, report) = match s.doc() {
        Ok(st) => super::colormgmt::paste_profiles(pasted, &st.doc, profile, mode != PasteMode::AllArtboards, clip.source_doc == Some(st.uid)),
        Err(_) => (None, vec![]),
    };
    let mut r = paste_clip(s, p, mode, converted.as_ref().unwrap_or(pasted), &choices);
    // What reading another app's art left out, and what its bitmap leaves out here.
    let notes: Vec<String> = clip.read_warnings.iter().cloned().chain(notes).collect();
    s.clipboard = clip;
    if let Ok(v) = &mut r {
        report_paste_profiles(v, report);
        append_read_warnings(v, notes);
    }
    r
}

/// Adds `notes`, the warnings of reading the art, to the `warnings` of a paste's `reply`, but for those
/// it has already: the read and the paste both bind the fonts a file carries, and warn alike.
fn append_read_warnings(reply: &mut Value, notes: Vec<String>) {
    if let Some(warnings) = reply["warnings"].as_array_mut() {
        let new: Vec<Value> = notes.into_iter().map(Value::from).filter(|note| !warnings.contains(note)).collect();
        warnings.extend(new);
    }
}

/// Adds what [`super::colormgmt::paste_profiles`] reported to a paste's `reply`.
pub(crate) fn report_paste_profiles(reply: &mut Value, report: Vec<Value>) {
    if report.iter().any(|line| line["blackPointCompensationSkipped"] == true) {
        reply["warning"] = json!(super::colormgmt::CMYK_BPC_WARNING);
    }
    if !report.is_empty() {
        reply["profileMismatch"] = json!(report);
    }
}

/// Place the objects of `clip` (a library graphic) into the active document centred on `center`,
/// as one undo step: their resources come along as a paste's do, a swatch whose name the document
/// gives another colour merged into the document's. In a CMYK document their RGB colors become
/// CMYK, as a paste's do ([`super::colormgmt::paste_profiles`]).
pub(crate) fn place_clip(s: &mut Session, clip: &Clipboard, center: craft_geom::Point) -> Result<Value> {
    let choices = SwatchChoices::parse(PasteMode::Library.label(), &json!({}))?;
    let st = s.doc()?;
    clip.check_paste_masks(st, 1)?;
    let (converted, _) = super::colormgmt::paste_profiles(clip, &st.doc, None, true, clip.source_doc == Some(st.uid));
    let mut reply = paste_clip(s, &json!({ "center": [center.x, center.y] }), PasteMode::Library, converted.as_ref().unwrap_or(clip), &choices)?;
    append_read_warnings(&mut reply, clip.read_warnings.clone());
    Ok(reply)
}

/// The artboards Paste in Place, in Front or in Back puts a copy on, in artboard order: `artboard`
/// (the active one, #693), else `artboards`, else, while the Artboard tool is chosen with several
/// artboards selected, those (noted in the journal as `artboards`, so a replay pastes on the same
/// ones); `None` when none is named. A named value that is not a whole number (null included), a
/// named index that is not an artboard of the document, a repeated one or an empty list is an
/// error; every value is checked for its form before any is checked against the artboards.
fn paste_targets(s: &mut Session, p: &Value, cmd: &str) -> Result<Option<Vec<usize>>> {
    let n = s.doc()?.doc.artboards.len();
    let single = p.get("artboard").map(|v| v.as_u64().map(index).ok_or_else(|| bad(cmd, "`artboard` must be a whole number"))).transpose()?;
    let entries = match p.get("artboards") {
        Some(v) => {
            let list = v.as_array().filter(|a| !a.is_empty()).ok_or_else(|| bad(cmd, "`artboards` must be a list of artboard indices"))?;
            let all = list.iter().map(|i| i.as_u64().map(index)).collect::<Option<Vec<usize>>>();
            Some(all.ok_or_else(|| bad(cmd, "`artboards` must contain whole numbers"))?)
        }
        None => None,
    };
    if single.is_some_and(|i| i >= n) {
        return Err(bad(cmd, "`artboard` must be the index of an artboard of the document"));
    }
    let listed = match entries {
        Some(mut all) => {
            if all.iter().any(|i| *i >= n) {
                return Err(bad(cmd, "`artboards` names an artboard the document does not have"));
            }
            all.sort_unstable();
            if all.windows(2).any(|w| w[0] == w[1]) {
                return Err(bad(cmd, "`artboards` names an artboard twice"));
            }
            Some(all)
        }
        None => None,
    };
    if let Some(i) = single {
        return Ok(Some(vec![i]));
    }
    if listed.is_some() {
        return Ok(listed);
    }
    let picked = artboard_tool_picks(s);
    if picked.is_empty() {
        return Ok(None);
    }
    s.note_journal("artboards", json!(picked));
    Ok(Some(picked))
}

/// The artboards of the active document the Artboard tool has selected, in artboard order, while
/// that tool is chosen with two or more of them selected; otherwise none. Indices the document
/// does not have are left out.
pub(crate) fn artboard_tool_picks(s: &Session) -> Vec<usize> {
    if s.tool_id() != "artboard" {
        return Vec::new();
    }
    let n = s.active().map_or(0, |d| d.doc.artboards.len());
    let mut picked: Vec<usize> = s.tool_options_of("artboard")["selected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64().and_then(|i| usize::try_from(i).ok()))
        .filter(|i| *i < n)
        .collect();
    picked.sort_unstable();
    picked.dedup();
    if picked.len() < 2 {
        picked.clear();
    }
    picked
}

/// Paste in Place, in Front or in Back onto artboards `targets`: one copy on each, where the objects
/// were on the artboard they were copied from. A copy from no artboard keeps its place on the first
/// target and its offset to that one on the others; without targets, the objects go where they were.
fn onto_artboards(doc: &Document, targets: Option<&[usize]>, clip: &Clipboard) -> Vec<Affine> {
    let rects: Vec<_> = targets.unwrap_or_default().iter().filter_map(|i| doc.artboards.get(*i)).map(|a| a.rect.origin()).collect();
    let Some(first) = rects.first().copied() else { return vec![Affine::IDENTITY] };
    let src = clip.source_artboard.map_or(first, |r| r.origin());
    rects.iter().map(|o| Affine::translate(*o - src)).collect()
}

/// The `center` that `p` gives a paste of `mode`, for the modes that take one.
fn paste_center(p: &Value, mode: PasteMode, cmd: &str) -> Result<Option<craft_geom::Point>> {
    match mode {
        PasteMode::Offset | PasteMode::Library => optional_point(p, "center", cmd),
        _ => Ok(None),
    }
}

/// The `artboardsAt` that `p` gives Paste.
fn paste_artboards_at(p: &Value, cmd: &str) -> Result<Option<craft_geom::Point>> {
    p.get("artboardsAt")
        .map(|v| finite_numbers::<2>(v).map(|[x, y]| craft_geom::Point::new(x, y)).ok_or_else(|| bad(cmd, "`artboardsAt` must be [x, y]")))
        .transpose()
}

/// Checks `swatchConflict` and `profileMismatch` for Edit paste commands, and `center`, `artboardsAt`,
/// `dx`, and `dy` for Paste and Paste without Formatting. Errors name the requested command `id`.
pub fn check_paste(id: &str, p: &Value) -> Result<()> {
    match id {
        "edit.paste" | "edit.pasteWithoutFormatting" => {
            check_numbers(p, &["dx", "dy"], id)?;
            paste_center(p, PasteMode::Offset, id)?;
            paste_artboards_at(p, id)?;
        }
        "edit.pasteInFront" | "edit.pasteInBack" | "edit.pasteInPlace" | "edit.pasteOnAllArtboards" => {}
        _ => return Ok(()),
    }
    super::clipboard::check_paste_answers(p, id)
}

/// Insert clipboard resources atomically in the active editable context using the requested placement mode.
fn paste_clip(s: &mut Session, p: &Value, mode: PasteMode, clip: &Clipboard, choices: &SwatchChoices) -> Result<Value> {
    let off = s.prefs.paste_offset;
    let boards_at = if mode == PasteMode::Offset { paste_artboards_at(p, "edit.paste")? } else { None };
    let center = paste_center(p, mode, "edit.paste")?;
    let targets = match mode {
        PasteMode::Front => paste_targets(s, p, "edit.pasteInFront")?,
        PasteMode::Back => paste_targets(s, p, "edit.pasteInBack")?,
        PasteMode::InPlace => paste_targets(s, p, "edit.pasteInPlace")?,
        _ => None,
    };
    let st = s.doc()?;
    let same_doc = clip.source_doc == Some(st.uid);
    let parent = st.target_parent_for_path()?;
    // Copied artboards come back with their art: together right of the last artboard, as they lay,
    // or centered on `artboardsAt`, or where they were (Paste in Place, in Front, in Back). Paste on
    // All Artboards pastes only the art.
    let boards = clip.artboards.iter().map(|a| a.rect).reduce(|a, b| a.union(b)).filter(|_| mode != PasteMode::AllArtboards).map(|all| {
        let dv = match (mode, boards_at) {
            (PasteMode::Offset, Some(c)) => c - all.center(),
            (PasteMode::Offset, None) => super::panelcmds::beside_artboards(&st.doc, all),
            _ => Vec2::ZERO,
        };
        (&clip.artboards, dv)
    });
    // Drawing modes (#3705): Draw Inside puts what Paste, Paste in Place and Paste on All
    // Artboards bring inside the object it draws into; Draw Behind puts what Paste in Place and
    // Paste on All Artboards bring behind the selection, as Paste in Back does. Paste in Front and
    // Paste in Back keep their own places, and copied artboards' art goes back into its layers.
    let modal = boards.is_none() && matches!(mode, PasteMode::Offset | PasteMode::InPlace | PasteMode::AllArtboards);
    // (Only with objects to paste: an artboard copied without art makes no clip group.)
    let inside = s.draw_inside.filter(|t| modal && !clip.nodes.is_empty() && s.draw_mode == crate::DrawMode::Inside && st.doc.node(*t).is_some());
    let behind = modal && mode != PasteMode::Offset && s.draw_mode == crate::DrawMode::Behind;
    let (front, back) = (mode == PasteMode::Front, mode == PasteMode::Back || behind);
    // Paste Remembers Layers (not while isolating a group or editing an opacity mask: pastes stay
    // in it, nor in Draw Inside); an artboard's art always goes back into its layers.
    // A drop goes into the current editable insertion context, not a same-named source layer.
    let remember = mode != PasteMode::Drag
        && inside.is_none()
        && ((st.doc.paste_remembers_layers && st.doc.mask_edit.is_none()) || boards.is_some())
        && parent.is_some_and(|p| st.doc.node(p).is_some_and(Node::is_layer));
    // Screen print marks copied with an artboard that is pasted once go back into the marks layer,
    // locked or hidden as it is.
    let pasted_once: Vec<u32> = match boards {
        Some((all, _)) => all.iter().map(|a| a.id).filter(|id| all.iter().filter(|a| a.id == *id).count() == 1).collect(),
        None => vec![],
    };
    let marks: Vec<bool> = clip.nodes.iter().map(|n| super::addons::screen_marks_of(n, &pasted_once)).collect();
    // Each object's remembered layer, found before anything is pasted: a hidden or locked one
    // refuses the whole paste.
    let remembered = if remember { remembered_layers(&st.doc, &clip.source_layers, &marks, same_doc)? } else { vec![] };
    // Front/back: relative to the selection (top-most / bottom-most selected object); with
    // nothing selected, the top / bottom of the current layer. Art other than paths goes beside
    // the compound path that holds the selected object, not into it.
    let anchor = if front || back {
        let order = st.selection.in_paint_order(&st.doc);
        let a = if front { order.last() } else { order.first() };
        let isolated_compound = st.isolation.is_some_and(|iso| st.doc.node(iso).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })));
        let can_enter_compound = clip.nodes.iter().all(|n| matches!(n.kind, NodeKind::Path { .. }))
            || (isolated_compound && clip.nodes.iter().all(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })));
        a.map(|id| paste_anchor(&st.doc, *id, can_enter_compound)).and_then(|id| st.doc.position(id))
    } else {
        None
    };
    // The point the objects are centered on, once the import below shows the bounds they have here.
    let center = center.filter(|_| boards.is_none());
    // They go in around the nearest point within the coordinate limit. Far past it, a coordinate has no digits left for
    // their size.
    let limit = st.doc.coord_limit();
    let start = center.map(|c| Point::new(c.x.clamp(-limit, limit), c.y.clamp(-limit, limit)));
    let placements: Vec<Affine> = match (mode, boards) {
        (_, Some((_, dv))) => vec![Affine::translate(dv)],
        (PasteMode::Offset | PasteMode::Library | PasteMode::Drag, None) => vec![match center {
            Some(_) => Affine::IDENTITY,
            None => Affine::translate((number_or(p, "dx", off, mode.label())?, number_or(p, "dy", off, mode.label())?)),
        }],
        (PasteMode::AllArtboards, None) => {
            let src = clip.source_artboard.or_else(|| st.doc.artboards.first().map(|a| a.rect)).map(|r| r.origin()).unwrap_or_default();
            st.doc.artboards.iter().map(|a| Affine::translate(a.rect.origin() - src)).collect()
        }
        // In place, in front, in back: onto the active artboard when the UI names it, or onto each
        // artboard the Artboard tool has selected.
        _ => onto_artboards(&st.doc, targets.as_deref(), clip),
    };
    // Guides alone don't follow a plain paste's offset or the view centre: they stay where they
    // were. With objects they move as the objects do.
    let guide_placements: Vec<Affine> = if !clip.nodes.is_empty() || !matches!(mode, PasteMode::Offset | PasteMode::Library | PasteMode::Drag) {
        placements.clone()
    } else {
        vec![Affine::IDENTITY]
    };
    clip.check_paste_masks(s.doc()?, placements.len())?;
    let fonts = RefCell::new(None);
    // Puts the objects into the document, moved by `by` from where the placements or `start` put them.
    let put = |d: &mut Document, sel: &mut Selection, by: Vec2| -> Result<Pasted> {
        let (mut placements, mut guide_placements) = (placements.clone(), guide_placements.clone());
        drop(fonts.take());
        // Converted colors are compared with the document's resources, as another document's are
        // (`Clipboard::import_into`); its images are still the document's own.
        let mut imported = clip.import_into(d, choices, same_doc)?;
        // Pasted type is measured in the document's composite fonts, those that came with it
        // included, also as the edit ends. They are registered once the paste is done.
        *fonts.borrow_mut() =
            (!d.composite_fonts.is_empty()).then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts));
        // A graphic is centered by the art that shows, which its size and thumbnail measure.
        if let Some(c) = start
            && let Some(b) = clip.pasted_bounds(d, &mut imported, mode == PasteMode::Library)
        {
            placements = vec![Affine::translate(c - b.center() + by)];
            guide_placements.clone_from(&placements);
        }
        // Draw Inside: the clip group of the object drawn into, made on the first paste.
        let into = inside.map(|t| super::create::draw_inside_group(d, t)).transpose()?;
        let made_boards: Vec<(u32, usize)> = boards
            .into_iter()
            .flat_map(|(all, dv)| all.iter().map(move |a| (a, dv)))
            .map(|(a, dv)| (a.id, super::panelcmds::push_artboard_copy(d, a, a.rect + dv)))
            .collect();
        let artboards: Vec<usize> = made_boards.iter().map(|(_, i)| *i).collect();
        // Screen print marks copied with an artboard pasted once belong to the pasted artboard.
        let board_ids: Vec<(u32, u32)> = made_boards
            .iter()
            .filter(|(src, _)| made_boards.iter().filter(|(s, _)| s == src).count() == 1)
            .filter_map(|(src, i)| d.artboards.get(*i).map(|a| (*src, a.id)))
            .collect();
        // The layers made for remembered layers the document lacks, by parent and name.
        let mut made = HashMap::new();
        // The marks layer made for screen print marks, kept apart from ordinary layers of its name.
        let mut made_marks: HashMap<(Option<NodeId>, String), NodeId> = HashMap::new();
        // Objects pasted into each parent so far (keeps their order in front and back pastes).
        let mut placed: BTreeMap<Option<NodeId>, usize> = BTreeMap::new();
        let mut new_ids = vec![];
        let parts: Vec<Arc<Node>> = clip.nodes.iter().cloned().map(Arc::new).collect();
        for xf in placements {
            let mut frames = HashMap::new();
            // A pasted connector is attached to the objects pasted with it, and pasted objects share the opacity
            // masks that the copied ones share. Each placement has masks of its own.
            let mut copies = d.reid_connector_parts(&parts);
            imported.apply_all(clip, &mut copies, d);
            let mut masks = TransformedMasks::default();
            for (k, (n, mut c)) in clip.nodes.iter().zip(copies).enumerate() {
                if !clip.text_threads.is_empty() {
                    pasted_frame_ids(n, &c, &mut frames);
                }
                // A pasted object never goes in as a clip group's clipping path, so a copied clipping
                // path comes back as an ordinary path that the path commands work on (#9227).
                c.set_clipping_path(false);
                let marks = board_ids.iter().any(|(from, to)| super::addons::retag_screen_marks(&mut c, *from, *to));
                let sc = vectorcraft_doc::Scaling { patterns: mode == PasteMode::Drag || clip.foreign, ..Default::default() };
                if xf != Affine::IDENTITY {
                    // A cross-document drag carries the graphic's appearance with it,
                    // including the pattern phase, independently of transform-tool settings.
                    // So does art read from another app's data.
                    move_pasted(&mut c, xf, sc, clip.foreign, &mut masks);
                }
                let layer = match remembered.get(k) {
                    Some(Some(Remembered::Layer(l))) => Some(*l),
                    Some(Some(Remembered::Make { parent, names })) => make_remembered(d, &mut made, &mut made_marks, marks, *parent, names)?,
                    _ => None,
                };
                let (par, idx) = match (into, anchor, layer) {
                    // Inside the object Draw Inside draws into, on top of what is in it already.
                    (Some(group), ..) => (Some(group), super::create::draw_inside_index(d, group)),
                    // Next to the anchor, unless the object goes back to another layer.
                    (None, Some((par, i, _)), l) if l.is_none() || l == par => {
                        let k = placed.get(&par).copied().unwrap_or(0);
                        (par, if front { i + 1 + k } else { i + k })
                    }
                    (None, _, l) => {
                        let par = l.or(parent);
                        (par, if back { placed.get(&par).copied().unwrap_or(0) } else { usize::MAX })
                    }
                };
                let compound_par = par.filter(|p| d.node(*p).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })));
                if let Some(par_id) = compound_par {
                    // A compound path draws its hidden members too, so hidden art goes beside it and stays hidden.
                    match c.kind {
                        NodeKind::Compound { children, .. } if c.visible => {
                            *placed.entry(par).or_default() += children.len();
                            for (offset, child) in children.into_iter().enumerate() {
                                let mut child_node = Arc::unwrap_or_clone(child);
                                child_node.appearance = Default::default();
                                if let NodeKind::Path { live, .. } = &mut child_node.kind {
                                    *live = None;
                                }
                                if child_node.extras().pixel_aligned {
                                    child_node.extras_mut().pixel_aligned = false;
                                }
                                let insert_idx = if idx == usize::MAX { usize::MAX } else { idx.saturating_add(offset) };
                                new_ids.push(d.insert(par, insert_idx, child_node)?);
                            }
                        }
                        NodeKind::Path { .. } if c.visible => {
                            c.appearance = Default::default();
                            if let NodeKind::Path { live, .. } = &mut c.kind {
                                *live = None;
                            }
                            // A path inside a compound path snaps with the compound path, whose property it takes.
                            if c.extras().pixel_aligned {
                                c.extras_mut().pixel_aligned = false;
                            }
                            *placed.entry(par).or_default() += 1;
                            new_ids.push(d.insert(par, idx, c)?);
                        }
                        _ => {
                            let outer_par = d.parent_of(par_id);
                            let above = placed.entry(outer_par).or_default();
                            let insert_idx = match d.position(par_id) {
                                // Each object put behind the compound path moves it up by one.
                                Some((_, i, _)) if back => i,
                                Some((_, i, _)) => {
                                    *above += 1;
                                    i.saturating_add(*above)
                                }
                                None => usize::MAX,
                            };
                            super::object::keep_pixel_aligned_with(&mut c, sc, &mut masks);
                            new_ids.push(d.insert(outer_par, insert_idx, c)?);
                        }
                    }
                } else {
                    super::object::keep_pixel_aligned_with(&mut c, sc, &mut masks);
                    super::buildcmds::clear_part_name(d, par, &mut c);
                    *placed.entry(par).or_default() += 1;
                    new_ids.push(d.insert(par, idx, c)?);
                }
            }
            d.text_threads.extend(copied_threads(&clip.text_threads, &frames));
        }
        limit_pasted(d, clip, placed.keys().copied().flatten(), &mut new_ids, &mut imported.warnings)?;
        super::intertwine::check_placed(d, &new_ids, mode.label())?;
        let mut masks = TransformedMasks::default();
        for id in &new_ids {
            super::object::keep_compound_aligned(d, *id, vectorcraft_doc::Scaling::default(), &mut masks);
        }
        // A pasted graph whose design the document has under the same name draws with the document's,
        // as those in the art of the symbols the paste added do already. The pasted instances'
        // changes to parts that were drawn again there are dropped.
        if !imported.kept_designs.is_empty() {
            super::graph::redraw_with_designs(d, &new_ids, &imported.kept_designs)?;
        }
        for (name, old) in &imported.redrawn_symbols {
            super::symboledit::follow_art_change(d, name, old);
        }
        // The graphs already in the document that draw with a design the paste added are drawn
        // again with it; the pasted ones already draw with it.
        if !imported.added_designs.is_empty() {
            super::graph::refresh_graphs(d, &imported.added_designs, &new_ids, &imported.added_symbols, &imported.added_patterns)?;
        }
        sel.set(new_ids.iter().copied());
        // Copied ruler guides (#3226): on the layer new art goes to, moved as the objects are (a
        // paste of guides alone keeps them where they were, but onto another artboard or every
        // artboard as the in-place pastes put art); they are selected with the objects.
        let guide_layer = parent.and_then(|p| if d.node(p).is_some_and(Node::is_layer) { Some(p) } else { d.layer_containing(p) });
        for xf in &guide_placements {
            let dv = xf.translation();
            for g in &clip.guides {
                let pos = g.moved(dv).pos;
                if pos.is_finite() {
                    sel.guides.push(d.add_ruler_guide(&vectorcraft_doc::Guide { pos, layer: guide_layer, ..g.clone() }));
                }
            }
        }
        // Pasted type arrives without the layout bounds cache: fill it so boxes and alignment are
        // right away (opening the file later would, but paste must not depend on a reopen).
        super::typecmd::refresh_bounds_of(d, &new_ids);
        Ok((new_ids, imported, artboards, into))
    };
    let (ids, imported, artboards, into) = run_paste(s, mode, center, put)?;
    drop(fonts);
    if let (Some(target), Some(group)) = (inside, into) {
        super::create::isolate_draw_inside_group(s, target, group)?;
    }
    // The Artboard tool selects the pasted artboards, the first one active.
    if !artboards.is_empty() && s.tool_id() == "artboard" {
        s.set_tool_option("selected", &json!(artboards));
    }
    Ok(json!({
        "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(),
        "guides": clip.guides.len() * guide_placements.len(),
        "artboard": artboards.first(),
        "artboards": artboards,
        "added": imported.added,
        "merged": imported.merged,
        "renamed": imported.renamed,
        "warnings": imported.warnings,
    }))
}

/// What a paste put into the document: the objects, what became of their resources, the artboards, and the clip
/// group that Draw Inside put the objects in.
type Pasted = (Vec<NodeId>, super::clipboard::resources::Imported, Vec<usize>, Option<NodeId>);

/// Runs `put`, which pastes the objects moved by the vector it gets, as an edit of `mode`. With a `center`, `put`
/// centers them there by the bounds they have as they go in. The end of an edit can change those bounds: type flows
/// again without the wrap objects and the frames it was copied from, and symbols are drawn again. When the settled
/// objects are off `center`, the paste is taken back and made again, moved by as much, unless the pixel grid moves all of
/// them and they are at most half a point off on each axis. The second paste is kept when it is closer, measured on the
/// axis where each of them is further off ([`max_axis_offset`]). When it is not, or is refused (it can reach past the
/// coordinate limit), the first one is made again. When the first one is refused because it reaches past that limit, it is
/// made again next to there, where the objects fit ([`fitting_move`]). Any other error of the first one is returned. What
/// is pasted in the end is reported with [`PASTE_NOT_CENTERED`] unless it counts as centered ([`is_centered`]).
fn run_paste(
    s: &mut Session,
    mode: PasteMode,
    center: Option<Point>,
    put: impl Fn(&mut Document, &mut Selection, Vec2) -> Result<Pasted>,
) -> Result<Pasted> {
    let first = |s: &mut Session| s.edit(mode.label(), |d, sel| put(d, sel, Vec2::ZERO));
    let Some(center) = center else { return first(s) };
    // For a paste refused for the coordinate limit, the move from there to where the objects fit.
    let fitting = Cell::new(None);
    // Pastes moved by `by`. Gives the paste, `None` when it was taken back, how far off the center the settled
    // objects are, `None` when they are on it, and whether that is to be reported. With `best`, the paste is kept
    // when it is closer than that.
    let attempt = |s: &mut Session, by: Vec2, best: Option<f64>| -> Result<(Option<Pasted>, Option<Vec2>, bool)> {
        let (added, settled) = (RefCell::new((vec![], vec![])), Cell::new((true, None, false)));
        let pasted = s.edit_validated(
            mode.label(),
            |d, sel| {
                let pasted = put(d, sel, by)?;
                *added.borrow_mut() = (pasted.0.clone(), sel.guides.clone());
                Ok(pasted)
            },
            |stage| {
                let added = added.borrow();
                let (ids, guides) = &*added;
                let off = |doc: &Document| {
                    let bounds = super::clipboard::placed_bounds(doc, ids, mode == PasteMode::Library);
                    bounds.map(|b| center - b.center()).filter(|off| !within(*off, ON_POINT))
                };
                match stage {
                    EditValidation::GlobalEditOutline { .. } => {}
                    EditValidation::OutOfRange { doc } => fitting.set(fitting_move(doc, ids, guides, off(doc).unwrap_or_default())),
                    EditValidation::BeforeCommit { doc, commit, .. } => {
                        let off = off(doc);
                        *commit = off.is_none_or(|off| match best {
                            Some(best) => max_axis_offset(off) < best,
                            None => within(off, BESIDE) && grid_moves(doc, ids) == GridMoves::All,
                        });
                        settled.set((*commit, off, off.is_some_and(|off| !is_centered(doc, ids, off))));
                    }
                }
                Ok(())
            },
        )?;
        let (kept, off, warn) = settled.get();
        Ok((kept.then_some(pasted), off, warn))
    };
    let (mut pasted, warn) = match attempt(s, Vec2::ZERO, None) {
        Ok((Some(pasted), _, _)) => return Ok(pasted),
        Ok((None, off, first_warning)) => {
            let off = off.unwrap_or_default();
            match attempt(s, off, Some(max_axis_offset(off))) {
                Ok((Some(pasted), _, warn)) => (pasted, warn),
                _ => (first(s)?, first_warning),
            }
        }
        // It stays at the place where it fits, however far off the center that is.
        Err(error) => match fitting.take().map(|by| attempt(s, by, Some(f64::INFINITY))).transpose()? {
            Some((Some(pasted), _, warn)) => (pasted, warn),
            _ => return Err(error),
        },
    };
    if warn {
        pasted.1.warnings.push(PASTE_NOT_CENTERED.into());
    }
    Ok(pasted)
}

/// For the pasted objects `ids` and ruler guides `guides` of `d`, which reach past the coordinate limit: the move nearest to
/// `off`, which centers the objects, that takes all of them onto the canvas. `None` when they fit nowhere.
fn fitting_move(d: &Document, ids: &[NodeId], guides: &[NodeId], off: Vec2) -> Option<Vec2> {
    let limit = d.coord_limit();
    // The guides move with the objects, so one along an axis has the same room there as they have.
    let mut b = ids.iter().filter_map(|id| d.node(*id)?.geometric_bounds()).reduce(|a, b| a.union(b))?;
    let mut slanted = vec![];
    for guide in guides.iter().filter_map(|id| d.ruler_guide(*id)) {
        let (normal, pos) = (guide.normal(), guide.pos);
        if normal.y == 0.0 {
            (b.x0, b.x1) = (b.x0.min(normal.x * pos), b.x1.max(normal.x * pos));
        } else if normal.x == 0.0 {
            (b.y0, b.y1) = (b.y0.min(normal.y * pos), b.y1.max(normal.y * pos));
        } else {
            slanted.push((normal, pos));
        }
    }
    // The least and the largest move along one direction that keep what reaches from `from` to `to` there between the limits,
    // `margin` from them where there is room.
    let span = |from: f64, to: f64, margin: f64| {
        let room = limit - (to - from) / 2.0;
        let edge = limit - margin.min(room);
        (room >= 0.0).then_some((-edge - from, edge - to))
    };
    let nearest = |margin: f64| {
        let ((x0, x1), (y0, y1)) = (span(b.x0, b.x1, margin)?, span(b.y0, b.y1, margin)?);
        let bands = slanted.iter().map(|&(normal, pos)| Some((normal, span(pos, pos, margin)?))).collect::<Option<Vec<_>>>()?;
        nearest_in_bands(off, Rect::new(x0, y0, x1, y1), &bands)
    };
    // What the pixel grid moves can end up to a point further on after another move, so it is kept that far from the edge
    // where there is room. The rest is for rounding.
    let margin = if grid_moves(d, ids) == GridMoves::Nothing { ON_POINT } else { 1.0 + ON_POINT };
    // Guides at an angle can have room for a smaller margin only.
    nearest(margin).or_else(|| nearest(ON_POINT / 100.0))
}

/// The point of `area` nearest to `to` that lies in every band of `bands`. The points of the band `(normal, (low, high))`
/// are from `low` to `high` along `normal`, which has the length 1, and the point can be a few millionths off that.
/// `None` when there is no such point.
fn nearest_in_bands(to: Vec2, area: Rect, bands: &[(Vec2, (f64, f64))]) -> Option<Vec2> {
    const ROUNDING: f64 = 1e-6;
    let in_area = |p: Vec2| Vec2::new(p.x.max(area.x0).min(area.x1), p.y.max(area.y0).min(area.y1));
    let sides = [(Vec2::new(1.0, 0.0), (area.x0, area.x1)), (Vec2::new(0.0, 1.0), (area.y0, area.y1))];
    let mut at = in_area(to);
    for (i, &(normal, (low, high))) in bands.iter().enumerate() {
        let edge = normal.dot(at).max(low).min(high);
        if (normal.dot(at) - edge).abs() <= ROUNDING {
            continue;
        }
        // `at`, the nearest point without this band, is past this edge of it. The nearest point with the band is then on the
        // edge, in the part of it that the area and the bands before this one share.
        let along = Vec2::new(-normal.y, normal.x);
        let (mut first, mut last) = (f64::NEG_INFINITY, f64::INFINITY);
        for &(other, (low, high)) in sides.iter().chain(bands.iter().take(i)) {
            let (start, slope) = (other.dot(normal) * edge, other.dot(along));
            let (low, high) = (low - ROUNDING - start, high + ROUNDING - start);
            if slope == 0.0 {
                // The other band runs along the edge, which is in it or beside it.
                if low > 0.0 || high < 0.0 {
                    return None;
                }
            } else {
                first = first.max((low / slope).min(high / slope));
                last = last.min((low / slope).max(high / slope));
            }
        }
        if first > last {
            return None;
        }
        at = in_area(normal * edge + along * along.dot(to).max(first).min(last));
    }
    Some(at)
}

/// What a paste says when its objects are not on the point it was to center them on, next to the edge of the canvas for
/// example.
pub const PASTE_NOT_CENTERED: &str = "The pasted objects could not be centered on the point.";

/// How far the center of pasted objects can be off the point on each axis to count as on it, and to count as beside it,
/// where the pixel grid can put them.
const ON_POINT: f64 = 1e-3;
const BESIDE: f64 = 0.5 + ON_POINT;

/// Whether neither part of `off` is over `limit`.
fn within(off: Vec2, limit: f64) -> bool {
    off.x.abs() <= limit && off.y.abs() <= limit
}

/// The larger absolute offset on either axis.
fn max_axis_offset(off: Vec2) -> f64 {
    off.x.abs().max(off.y.abs())
}

/// Whether the objects `ids` of `d` count as centered on a point that their center is `off` from. With art among them
/// that the pixel grid moves, they also do up to half a point away on each axis.
fn is_centered(d: &Document, ids: &[NodeId], off: Vec2) -> bool {
    within(off, ON_POINT) || within(off, BESIDE) && grid_moves(d, ids) != GridMoves::Nothing
}

/// Moves pasted object `node` by `xf`. The unlinked opacity masks of art read from another app's data
/// (`foreign`) move with it, as those of placed art do. `masks` is for all the objects of one placement, which go on
/// sharing their masks.
fn move_pasted(node: &mut Node, xf: Affine, scaling: vectorcraft_doc::Scaling, foreign: bool, masks: &mut TransformedMasks) {
    if foreign {
        vectorcraft_doc::pattern::place_art_with(node, xf, scaling, masks);
    } else {
        node.transform_with(xf, scaling, masks);
    }
}

/// Brings the objects `ids`, pasted from `clip` into `parents`, within the caps for nesting when they
/// were read from another app's data. That art fits in a layer, 2 deep, as it was read. What nests
/// too deep below that is merged or left out, as Place does, with a warning in `notes`, and `ids`
/// becomes what is left of the objects. A path whose pattern paint is left out stays, as Place keeps
/// it. An error when no object is left, or only hidden ones of art that showed. A clipping path counts
/// as an object when it paints, or when a group or layer around it paints its members.
fn limit_pasted(
    d: &mut Document,
    clip: &Clipboard,
    parents: impl Iterator<Item = NodeId>,
    ids: &mut Vec<NodeId>,
    notes: &mut Vec<String>,
) -> Result<()> {
    if !clip.foreign {
        return Ok(());
    }
    for parent in parents {
        let up = d.ancestry(parent).unwrap_or_default();
        let depth = up.len() + 1;
        if !(3..=vectorcraft_doc::MAX_DEPTH).contains(&depth) {
            continue;
        }
        let painted = up.iter().filter_map(|id| d.node(*id)).any(|n| n.appearance.paints_members());
        let all: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
        // Nothing an object holds fits at the cap: the edit refuses a group there. A compound path
        // becomes one path.
        let group =
            |c: &Arc<Node>| all.contains(&c.id) && !matches!(c.kind, NodeKind::Compound { .. }) && c.children().is_some_and(|held| !held.is_empty());
        if depth == vectorcraft_doc::MAX_DEPTH && d.node(parent).and_then(Node::children).is_some_and(|held| held.iter().any(group)) {
            continue;
        }
        let held = std::mem::take(d.children_mut(Some(parent))?);
        let shown = held.iter().any(|c| all.contains(&c.id) && c.visible);
        let (mut children, mut left, mut changed) = (Vec::with_capacity(held.len()), vec![], false);
        // Only the pasted objects are limited: the edit refuses a paste that would draw others too deep.
        for run in held.chunk_by(|a, b| all.contains(&a.id) == all.contains(&b.id)) {
            let mut run = run.to_vec();
            if run.first().is_some_and(|c| all.contains(&c.id)) {
                changed |= d.limit_art_noting(&mut run, depth, notes);
                left.extend(run.iter().cloned());
            }
            children.extend(run);
        }
        if changed {
            if !left.iter().any(|n| (n.visible || !shown) && super::place::holds_art(n, painted)) {
                return Err(EngineError::Other(crate::TOO_DEEP.into()));
            }
            let pasted: std::collections::HashSet<NodeId> = held.iter().map(|c| c.id).filter(|id| all.contains(id)).collect();
            ids.retain(|id| !pasted.contains(id));
            ids.extend(left.iter().map(|c| c.id));
        }
        *d.children_mut(Some(parent))? = children;
    }
    Ok(())
}

/// The threads of `threads` whose every frame `frames` maps to a copy, as threads of the copies
/// in the same order. A thread with a frame left behind has no copy: its copied frames stand alone.
fn copied_threads(threads: &[Vec<NodeId>], frames: &HashMap<NodeId, NodeId>) -> Vec<Vec<NodeId>> {
    threads.iter().filter_map(|thread| thread.iter().map(|id| frames.get(id).copied()).collect()).collect()
}

/// What pasted art goes beside: `id`, or the compound path holding it when the art cannot enter
/// the compound path (a compound path holds paths only; compound paths unpack into isolated compounds).
fn paste_anchor(doc: &Document, id: NodeId, can_enter_compound: bool) -> NodeId {
    match doc.parent_of(id) {
        Some(p) if !can_enter_compound && doc.node(p).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Compound { .. })) => p,
        _ => id,
    }
}

/// Where Paste Remembers Layers puts an object: a layer or sublayer of the document, or new
/// layers `names`, each inside the one before, the first under `parent` (none: on top).
#[derive(Clone, Debug, PartialEq)]
enum Remembered {
    Layer(NodeId),
    Make { parent: Option<NodeId>, names: Vec<String> },
}

/// [`remembered_layer`] for each object's source layer, worked out once for each layer. The objects
/// `marks` marks are screen print marks groups, which may go back into the marks layer while it
/// is locked or hidden.
fn remembered_layers(d: &Document, sources: &[Option<SourceLayer>], marks: &[bool], same_doc: bool) -> Result<Vec<Option<Remembered>>> {
    let mut found: HashMap<(&SourceLayer, bool), Remembered> = HashMap::new();
    sources
        .iter()
        .enumerate()
        .map(|(k, src)| {
            // A marks group goes into the marks layer even when the layer it was copied from has
            // no name.
            if marks.get(k).copied().unwrap_or(false) && src.is_none() {
                return Ok(Some(marks_layer_target(d)));
            }
            let Some(src) = src else { return Ok(None) };
            let key = (src, marks.get(k).copied().unwrap_or(false));
            if let Some(r) = found.get(&key) {
                return Ok(Some(r.clone()));
            }
            let r = remembered_layer(d, src, key.1, same_doc)?;
            found.insert(key, r.clone());
            Ok(Some(r))
        })
        .collect()
}

/// The layer `src` names in `d`. In the document it was copied from, the layer that held the
/// object is kept while it is there with its name, wherever it was moved; else the layers around
/// it still where they were (by id) are kept. Below them, and in another document from the top,
/// each name is matched among the layers inside the one above (the topmost of the same name whose
/// layers match the most names, a shown and unlocked one first). The names left unmatched are
/// made. A matched layer that is hidden or locked, or inside one that is, is an error. A screen
/// print marks group (`marks`) goes into the document's marks layer, locked or hidden as it is,
/// or into a new top-level marks layer when the document has none.
fn remembered_layer(d: &Document, src: &SourceLayer, marks: bool, same_doc: bool) -> Result<Remembered> {
    // A marks group goes into the document's marks layer, never into an ordinary layer of the
    // same name.
    if marks {
        return Ok(marks_layer_target(d));
    }
    let held = |id: &NodeId| d.node(*id).is_some_and(|n| n.is_layer() && n.name.as_ref() == src.names.last());
    let kept = if same_doc && src.ids.last().is_some_and(held) {
        src.ids.len()
    } else if same_doc {
        (1..=src.ids.len())
            .rev()
            .find(|&j| d.node(src.ids[j - 1]).is_some_and(Node::is_layer) && d.ancestry(src.ids[j - 1]).is_some_and(|a| a == src.ids[..j]))
            .unwrap_or(0)
    } else {
        0
    };
    let rest = &src.names[kept..];
    let (end, matched, _) = named_chain(d, kept.checked_sub(1).map(|j| src.ids[j]), rest);
    if let Some(l) = end
        && !d.ancestry(l).is_some_and(|a| a.iter().all(|i| d.node(*i).is_some_and(|n| n.visible && !n.locked)))
    {
        return Err(EngineError::Other("the target layer is locked or hidden".into()));
    }
    Ok(match end {
        Some(l) if matched == rest.len() => Remembered::Layer(l),
        parent => Remembered::Make { parent, names: rest[matched..].to_vec() },
    })
}

/// Where a screen print marks group goes: the document's marks layer, locked or hidden as it is,
/// or a new top-level marks layer when the document has none.
fn marks_layer_target(d: &Document) -> Remembered {
    match super::addons::screen_marks_layer(d) {
        Some(l) => Remembered::Layer(l),
        None => Remembered::Make { parent: None, names: vec![super::addons::SCREEN_MARKS_LAYER.to_string()] },
    }
}

/// The deepest chain of layers inside `parent` (none: the top level) named `names` one inside the
/// other: its last layer (`parent` when none matches), how many names it matched and whether all
/// its layers are shown and unlocked. Of chains as deep, the topmost shown and unlocked one wins.
fn named_chain(d: &Document, parent: Option<NodeId>, names: &[String]) -> (Option<NodeId>, usize, bool) {
    let mut best = (parent, 0, true);
    let Some((name, rest)) = names.split_first() else { return best };
    let siblings = match parent {
        None => Some(&d.layers),
        Some(p) => d.node(p).and_then(Node::children),
    };
    // Ordinary art never goes into the screen print marks layer by its name.
    let marks_layer = parent.is_none().then(|| super::addons::screen_marks_layer(d)).flatten();
    for l in siblings.into_iter().flatten().rev().filter(|l| l.is_layer() && l.name.as_deref() == Some(name.as_str()) && Some(l.id) != marks_layer) {
        let (end, n, open) = named_chain(d, Some(l.id), rest);
        let chain = (end, n + 1, open && l.visible && !l.locked);
        if (chain.1, chain.2) > (best.1, best.2) {
            best = chain;
        }
    }
    best
}

/// Makes the layers of a `Remembered::Make` for one pasted object. The marks layer for a screen
/// print marks group (`marks`) is made apart from ordinary layers of its name (`made_marks`) and
/// becomes the marks layer, so Create Screen Print Marks finds the copy there.
fn make_remembered(
    d: &mut Document,
    made: &mut HashMap<(Option<NodeId>, String), NodeId>,
    made_marks: &mut HashMap<(Option<NodeId>, String), NodeId>,
    marks: bool,
    parent: Option<NodeId>,
    names: &[String],
) -> Result<Option<NodeId>> {
    let is_marks = marks && parent.is_none() && matches!(names, [n] if n == super::addons::SCREEN_MARKS_LAYER);
    let last = make_layers(d, if is_marks { made_marks } else { made }, parent, names)?;
    if let (true, Some(l)) = (is_marks, last) {
        super::addons::adopt_screen_marks_layer(d, l);
    }
    Ok(last)
}

/// Layers `names`, each inside the one before, the first under `parent` (none: on top); `made`
/// keeps the ones a paste has made, by parent and name, so they are made once. The last one, or
/// none when `names` is empty.
fn make_layers(
    d: &mut Document,
    made: &mut HashMap<(Option<NodeId>, String), NodeId>,
    parent: Option<NodeId>,
    names: &[String],
) -> Result<Option<NodeId>> {
    let mut at = parent;
    for name in names {
        let key = (at, name.clone());
        let id = match made.get(&key) {
            Some(id) => *id,
            None => {
                let id = match at {
                    None => d.add_layer(Some(name)),
                    Some(p) => {
                        let layer = super::layer::make_layer(d, Some(name));
                        d.insert(Some(p), usize::MAX, layer)?
                    }
                };
                made.insert(key, id);
                id
            }
        };
        at = Some(id);
    }
    Ok(at.filter(|_| !names.is_empty()))
}

fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let roots = selected_roots(s)?;
    let dx = number_or(p, "dx", 0.0, "edit.duplicate")?;
    let dy = number_or(p, "dy", 0.0, "edit.duplicate")?;
    let ids = s.edit("Duplicate", |d, sel| duplicate_in(d, sel, &roots, Affine::translate((dx, dy))))?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>() }))
}

/// Duplicate `roots` directly above each original, transform the copies, select them
/// ([`copy_above`]).
pub(crate) fn duplicate_in(d: &mut Document, sel: &mut vectorcraft_doc::Selection, roots: &[NodeId], xf: Affine) -> Result<Vec<NodeId>> {
    duplicate_beside(d, sel, roots, xf, false)
}

/// [`duplicate_in`], with each copy directly below its original when `below` is true
/// ([`copy_beside`]).
pub(crate) fn duplicate_beside(
    d: &mut Document,
    sel: &mut vectorcraft_doc::Selection,
    roots: &[NodeId],
    xf: Affine,
    below: bool,
) -> Result<Vec<NodeId>> {
    let mut masks = TransformedMasks::default();
    let out = copy_beside(d, roots, below, |_, _, c| {
        c.transform_with(xf, true, &mut masks);
        super::object::keep_pixel_aligned_with(c, true.into(), &mut masks);
    })?;
    sel.set(out.iter().copied());
    Ok(out)
}

/// Copy `roots` directly above each original and return the copies' ids. `change` gets the
/// document, each original and its copy before the copy goes in, and must leave the document's
/// tree as it is. The copies take new ids in the order of `roots`, the first copies of every root
/// before the second copies of roots listed twice. Roots inside another root are copied one at a
/// time: each copy is made from the document as the copies before it left it. Copied type whose
/// layout caches [`Document::reid`] dropped has them again.
pub(crate) fn copy_above(d: &mut Document, roots: &[NodeId], change: impl FnMut(&mut Document, &Node, &mut Node)) -> Result<Vec<NodeId>> {
    copy_beside(d, roots, false, change)
}

/// [`copy_above`], with each copy directly below its original, in the same parent, when `below`
/// is true.
pub(crate) fn copy_beside(
    d: &mut Document,
    roots: &[NodeId],
    below: bool,
    mut change: impl FnMut(&mut Document, &Node, &mut Node),
) -> Result<Vec<NodeId>> {
    let paths = d.index_paths(roots.iter().copied());
    let mut found: Vec<_> = roots.iter().filter_map(|id| paths.get(id)).collect();
    found.sort_unstable();
    let twice = found.windows(2).any(|w| w[1] == w[0]);
    if !twice || found.windows(2).any(|w| w[1] != w[0] && w[1].starts_with(w[0])) {
        return copy_round(d, roots, below, &mut change);
    }
    // Every root once, then the roots listed again, and so on: each round is a whole set of copies,
    // with its own threads and connectors.
    let mut seen: HashMap<NodeId, usize> = HashMap::new();
    let mut rounds: Vec<Vec<(usize, NodeId)>> = vec![];
    for (at, id) in roots.iter().enumerate().filter(|(_, id)| paths.contains_key(id)) {
        let n = seen.entry(*id).or_default();
        if rounds.len() == *n {
            rounds.push(vec![]);
        }
        rounds[*n].push((at, *id));
        *n += 1;
    }
    let mut out = vec![];
    for round in rounds {
        let ids: Vec<NodeId> = round.iter().map(|(_, id)| *id).collect();
        out.extend(round.iter().map(|(at, _)| *at).zip(copy_round(d, &ids, below, &mut change)?));
    }
    out.sort_unstable_by_key(|(at, _)| *at);
    Ok(out.into_iter().map(|(_, id)| id).collect())
}

/// One set of [`copy_beside`]'s copies, in which a thread or a connector can only join copies of
/// the same set. The copies of objects that share an opacity mask share one copy of it.
fn copy_round(d: &mut Document, roots: &[NodeId], below: bool, change: &mut impl FnMut(&mut Document, &Node, &mut Node)) -> Result<Vec<NodeId>> {
    let paths = d.index_paths(roots.iter().copied());
    let mut found: Vec<_> = roots.iter().filter_map(|id| paths.get(id)).collect();
    found.sort_unstable();
    // The copies of the text frames, by original: a thread whose every frame is copied is copied too.
    let mut frames = HashMap::new();
    let out = if found.windows(2).all(|w| !w[1].starts_with(w[0])) {
        let mut copies = Vec::with_capacity(roots.len());
        let mut out = Vec::with_capacity(roots.len());
        let sources: Vec<(NodeId, Arc<Node>)> = roots.iter().filter_map(|id| Some((*id, Arc::new(d.node_at(paths.get(id)?)?.clone())))).collect();
        // Copied together, so a connector stays bound to the objects copied with it.
        let parts: Vec<Arc<Node>> = sources.iter().map(|(_, n)| Arc::clone(n)).collect();
        let made = d.reid_connector_parts(&parts);
        for ((id, n), mut c) in sources.into_iter().zip(made) {
            pasted_frame_ids(&n, &c, &mut frames);
            c.set_clipping_path(false);
            change(d, &n, &mut c);
            out.push(c.id);
            copies.push((id, vec![c]));
        }
        if !copies.is_empty() {
            if below {
                d.insert_below(copies)?;
            } else {
                d.insert_beside(copies, false)?;
            }
        }
        out
    } else {
        let (mut out, mut masks) = (vec![], ChangedMasks::default());
        for id in roots {
            let Some((par, idx, _)) = d.position(*id) else { continue };
            let Some(n) = d.node(*id).cloned().map(Arc::new) else { continue };
            let Some(mut c) = d.reid_connector_parts_with(std::slice::from_ref(&n), &mut masks).pop() else { continue };
            pasted_frame_ids(&n, &c, &mut frames);
            c.set_clipping_path(false);
            change(d, &n, &mut c);
            out.push(d.insert(par, if below { idx } else { idx + 1 }, c)?);
        }
        out
    };
    // The edit re-flows the new thread, which marks the copied frames that continue a paragraph.
    let threads = copied_threads(&d.text_threads, &frames);
    d.text_threads.extend(threads);
    super::typecmd::refresh_bounds_of(d, &out);
    Ok(out)
}

#[allow(dead_code)]
pub(crate) fn arc_nodes(v: Vec<Node>) -> Vec<Arc<Node>> {
    v.into_iter().map(Arc::new).collect()
}

#[cfg(test)]
mod tests;
