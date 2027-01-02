use serde_json::Value;

use super::{VectorcraftApp, canvas, dialogs, fileio, io, menus, panels};
use crate::placing;
use crate::state::ReplaceFontWarning;

/// The last repeatable Pathfinder operation completed by a command or atomic batch.
fn completed_pathfinder_operation<'a>(id: &'a str, params: &'a Value) -> Option<&'a str> {
    let tracked = |id: &'a str| id.strip_prefix("object.pathfinder.").filter(|op| panels::pathfinder::operation_label(op).is_some());
    if id == "command.batch" {
        params.get("commands")?.as_array()?.iter().rev().find_map(|step| step.get("command").and_then(Value::as_str).and_then(tracked))
    } else {
        tracked(id)
    }
}

/// Whether the completed command or playback kept a paste.
fn pastes(id: &str, params: &Value, reply: &Value) -> bool {
    let paste = |id: &str| id.starts_with("edit.paste");
    match id {
        "command.batch" => {
            params["discard"] != true && params["commands"].as_array().into_iter().flatten().filter_map(|step| step["command"].as_str()).any(paste)
        }
        "actionStudio.play" => reply["stepCommands"].as_array().into_iter().flatten().filter_map(Value::as_str).any(paste),
        _ => paste(id),
    }
}

/// The reply of the Image Trace that `id` made: the command's own, or that of the first of its trace steps with
/// notes, else of its first trace step. `None` without a trace, and for a batch that undoes its steps.
fn trace_reply<'a>(id: &str, params: &'a Value, v: &'a Value) -> Option<&'a Value> {
    let traces = |id: &str| matches!(id, "imageTrace.make" | "imageTrace.makeAndExpand");
    let steps = match id {
        "command.batch" if params["discard"] != true => params["commands"].as_array()?,
        "actionStudio.play" => v["stepCommands"].as_array()?,
        _ => return traces(id).then_some(v),
    };
    let results = v["results"].as_array()?;
    let traced: Vec<&Value> = results
        .iter()
        .zip(steps)
        .filter(|(_, step)| step.as_str().or_else(|| step["command"].as_str()).is_some_and(traces))
        .map(|(result, _)| result)
        .collect();
    let with_notes = traced.iter().find(|result| result["warnings"].as_array().is_some_and(|notes| !notes.is_empty()));
    with_notes.or(traced.first()).copied()
}

/// The warnings and notes of the reply `v` that the status bar shows. `cut.export`
/// lists its encoding's warnings, which a cut file written once the replace question is answered reports here, and Use
/// Profile Defaults lists the color profiles and fonts of the profile's file that can't be used. Engine open,
/// template, library item and Revert replies list import and color-policy warnings, and so do the replies of
/// the commands that embed linked images and replace embedded ones. Choosing or stepping to a data set and relinking
/// list the image files whose embedded CMYK profile can't be used. Link updates list image warnings, and paste
/// commands list those of the import that loaded the art, its images and its swatches. `prefs.import` warns when the
/// build cannot show the imported Regular-Width Tab Titles setting. Direct saves include warnings from the save and
/// any omitted draft. `file.place` lists import and placement warnings. `library.use` lists placement
/// warnings, including when saved wrap shapes are kept. `swatch.library.save` names the gradients that a CSS file
/// holds without some of their stops. `graphicStyle.saveLibrary` warns about styles that earlier apps draw differently. Deleting a library or its items warns when the file of a linked graphic stays.
fn reply_warnings<'a>(id: &str, v: &'a Value) -> Option<Vec<&'a str>> {
    let mut warnings = panels::primary_warnings(v);
    // A pending warning about the fonts joins `warning` also when the command lists it itself.
    let primary = warnings.clone();
    let added = |list: &'a Value| {
        let notes = list.as_array().into_iter().flatten().filter_map(Value::as_str);
        notes.filter(|note| !note.is_empty() && !primary.iter().any(|shown| shown.contains(*note))).collect::<Vec<_>>()
    };
    if matches!(
        id,
        "cut.export"
            | "cut.exportPdfs"
            | "dataset.next"
            | "dataset.prev"
            | "dataset.select"
            | "document.open"
            | "document.save"
            | "file.newFromTemplate"
            | "file.newProfiles.applyDefaults"
            | "file.place"
            | "file.revert"
            | "graphicStyle.saveLibrary"
            | "library.delete"
            | "library.editGraphic"
            | "library.editText"
            | "library.removeItem"
            | "library.use"
            | "links.embed"
            | "links.relink"
            | "links.replaceEmbedded"
            | "links.unembed"
            | "links.update"
            | "prefs.import"
            | "swatch.library.save"
    ) || id.starts_with("edit.paste")
    {
        warnings.extend(added(&v["warnings"]));
    }
    if id == "text.useDocumentFonts" {
        warnings.extend(added(&v["notes"]));
    }
    (!warnings.is_empty()).then_some(warnings)
}

/// The warning that asks for a new selection after a layout refresh ended the Type edit.
const FONT_RESELECTION: &str = vectorcraft_engine::FONT_REFLOW_SELECTION_WARNING;

fn is_type_reflow_warning(note: &str) -> bool {
    matches!(note, FONT_RESELECTION | vectorcraft_engine::KEPT_SHAPES | vectorcraft_engine::NOT_WRAPPED_AGAIN)
}

/// Whether `note` is a Type reflow warning or one that the engine joined with others.
fn holds_type_reflow_warning(note: &str) -> bool {
    [FONT_RESELECTION, vectorcraft_engine::KEPT_SHAPES, vectorcraft_engine::NOT_WRAPPED_AGAIN].iter().any(|warning| note.contains(warning))
}

fn append_unique_warnings<'a>(warnings: &mut Vec<&'a str>, notes: impl IntoIterator<Item = &'a str>) {
    for note in notes {
        if !warnings.contains(&note) {
            warnings.push(note);
        }
    }
}

/// The warnings that the engine joined in `note`, without the one that pixels hidden by a color mask show. A note
/// without that one is given whole.
fn without_lost_mask(note: &str) -> Vec<&str> {
    if note.contains(vectorcraft_engine::MASK_NOT_MADE) {
        note.split("; ").filter(|part| *part != vectorcraft_engine::MASK_NOT_MADE).collect()
    } else {
        vec![note]
    }
}

/// Whether the reply `v` of any command says that pixels hidden by a color mask show, in its `warning` or in its list
/// of `warnings`. Print and exports give it only in the list, which [`reply_warnings`] does not read for them.
fn tells_lost_mask(v: &Value) -> bool {
    let listed = v["warnings"].as_array().into_iter().flatten();
    listed.chain([&v["warning"]]).filter_map(Value::as_str).any(|note| note.contains(vectorcraft_engine::MASK_NOT_MADE))
}

/// The status bar shows warnings from the reply itself or from the first step that has warnings.
/// A later font refresh can end the Type edit, so also keep its warning asking for a new selection.
/// Also keep the warning of a later step that an image shows pixels that its color mask hid. A batch that
/// discards its steps gives this warning only for the artwork that they wrote or returned.
/// A batch that discards its steps gives no other warning about pasted or placed art.
/// Batch and Action Studio playback results are paired with their command IDs in execution order.
fn command_status_warning<'a>(id: &'a str, params: &'a Value, v: &'a Value) -> Option<(Vec<&'a str>, &'a str)> {
    match id {
        "command.batch" | "actionStudio.play" => {
            let mut first = reply_warnings(id, v).map(|warnings| (warnings, id));
            let (discard, steps) = if id == "command.batch" {
                (params["discard"] == true, params["commands"].as_array())
            } else {
                (false, v["stepCommands"].as_array())
            };
            let (Some(results), Some(steps)) = (v["results"].as_array(), steps) else {
                return first;
            };
            // Pending Type reflow warnings stand beside the first step warning. A batch's own
            // warning still takes precedence over its steps.
            let pending_type_warnings = first.take_if(|(warnings, _)| {
                v["warning"].as_str().is_some_and(|note| note.split("; ").all(is_type_reflow_warning))
                    && warnings.iter().flat_map(|note| note.split("; ")).all(is_type_reflow_warning)
            });
            for (result, step) in results.iter().zip(steps) {
                let source_id = step.as_str().or_else(|| step["command"].as_str()).unwrap_or_default();
                // The masks of an undone step hide their pixels again. What the step wrote or returned stays as it is.
                let gives_output = vectorcraft_engine::writes_artwork(source_id) || source_id == "document.serialize";
                let undone = discard && !gives_output;
                match &mut first {
                    // An undone paste or placement leaves no art. Report a lost text selection anyway.
                    None if discard && (source_id == "file.place" || source_id.starts_with("edit.paste")) => {
                        let lost = reply_warnings(source_id, result).into_iter().flatten().any(|note| note.contains(FONT_RESELECTION));
                        first = lost.then(|| (vec![FONT_RESELECTION], id));
                    }
                    None if undone => {
                        let notes = reply_warnings(source_id, result).into_iter().flatten();
                        let kept: Vec<_> = notes.flat_map(without_lost_mask).collect();
                        first = (!kept.is_empty()).then_some((kept, source_id));
                    }
                    None => first = reply_warnings(source_id, result).map(|warnings| (warnings, source_id)),
                    Some((warnings, _)) if vectorcraft_engine::refreshes_fonts(source_id) => {
                        append_unique_warnings(warnings, reply_warnings(source_id, result).into_iter().flatten());
                    }
                    _ => {}
                }
                if !undone && tells_lost_mask(result) {
                    let (warnings, _) = first.get_or_insert_with(|| (Vec::new(), source_id));
                    if !warnings.iter().any(|note| note.contains(vectorcraft_engine::MASK_NOT_MADE)) {
                        warnings.push(vectorcraft_engine::MASK_NOT_MADE);
                    }
                }
            }
            if let Some((pending, source_id)) = pending_type_warnings {
                let (warnings, _) = first.get_or_insert_with(|| (Vec::new(), source_id));
                append_unique_warnings(warnings, pending.into_iter().flat_map(|note| note.split("; ")));
            }
            first
        }
        "plugin.panelEvent" => panels::command_warnings(v).map(|warnings| (warnings, id)),
        _ => reply_warnings(id, v).map(|warnings| (warnings, id)),
    }
}

/// A direct command reply can show both its preview warning and its list of warnings.
#[cfg(test)]
#[test]
fn command_status_warning_keeps_preview_and_listed_warnings() {
    let reply = serde_json::json!({"warning": "Preview warning", "warnings": ["Profile warning", "Font warning"]});
    for id in [
        "cut.export",
        "dataset.next",
        "dataset.prev",
        "dataset.select",
        "file.newProfiles.applyDefaults",
        "file.place",
        "library.use",
        "links.embed",
        "links.relink",
        "links.replaceEmbedded",
        "links.unembed",
        "links.update",
        "edit.paste",
        "edit.pasteInPlace",
        "edit.pasteOnAllArtboards",
    ] {
        assert_eq!(command_status_warning(id, &Value::Null, &reply), Some((vec!["Preview warning", "Profile warning", "Font warning"], id)));
    }
}

/// A warning that the reply has in both places, alone or joined with another one, shows once.
#[cfg(test)]
#[test]
fn command_status_warning_shows_a_warning_listed_twice_once() {
    let kept = vectorcraft_engine::KEPT_SHAPES;
    let joined = format!("Preview warning {kept}");
    for (id, list) in [("edit.paste", "warnings"), ("file.place", "warnings"), ("text.useDocumentFonts", "notes")] {
        for warning in [kept, joined.as_str()] {
            let reply = serde_json::json!({"warning": warning, list: [kept, "Font warning"]});
            assert_eq!(command_status_warning(id, &Value::Null, &reply), Some((vec![warning, "Font warning"], id)));
        }
    }
}

#[cfg(test)]
#[test]
fn command_status_warning_reads_preferences_import_warnings() {
    let id = "prefs.import";
    let reply = serde_json::json!({"imported": 1, "warnings": ["W"]});
    assert_eq!(command_status_warning(id, &Value::Null, &reply), Some((vec!["W"], id)));

    let reply = serde_json::json!({"imported": 1});
    assert_eq!(command_status_warning(id, &Value::Null, &reply), None);
}

#[cfg(test)]
#[test]
fn a_saved_style_library_shows_its_warnings_alone_and_in_a_batch() {
    let id = "graphicStyle.saveLibrary";
    let reply = serde_json::json!({"count": 1, "warnings": ["W"]});
    assert_eq!(command_status_warning(id, &Value::Null, &reply), Some((vec!["W"], id)));
    let batch = serde_json::json!({"results": [reply]});
    let params = serde_json::json!({"commands": [{"command": id}]});
    assert_eq!(command_status_warning("command.batch", &params, &batch), Some((vec!["W"], id)));
}

#[cfg(test)]
#[test]
fn a_discarded_batch_does_not_report_placed_art_warnings() {
    let params = serde_json::json!({
        "discard": true,
        "commands": [{"command": "file.place"}, {"command": "library.use"}],
    });
    let reply = serde_json::json!({"results": [{"warnings": ["Placement warning"]}, {"warnings": ["Library note"]}]});
    assert_eq!(command_status_warning("command.batch", &params, &reply), Some((vec!["Library note"], "library.use")));
}

/// A Type reflow warning that a paste joins with another one keeps the paste's notes in the status bar, and a
/// batch that undoes the paste still reports the lost text selection.
#[cfg(test)]
#[test]
fn a_joined_type_reflow_warning_of_a_paste_stays_in_sight() {
    use serde_json::json;

    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    for kept in [FONT_RESELECTION, vectorcraft_engine::KEPT_SHAPES, vectorcraft_engine::NOT_WRAPPED_AGAIN] {
        let joined = format!("Preview warning; {kept}");
        let reply = json!({"warning": joined, "warnings": [kept, "Font warning"]});
        let before = app.ui.status_sets;
        app.report_command_reply_status("edit.paste", &Value::Null, &reply, before, false);
        assert_eq!(app.ui.status, format!("{joined}; Font warning"));

        let params = json!({"discard": true, "commands": [{"command": "edit.paste"}]});
        let batch = json!({"results": [reply]});
        let expected = (kept == FONT_RESELECTION).then(|| (vec![FONT_RESELECTION], "command.batch"));
        assert_eq!(command_status_warning("command.batch", &params, &batch), expected);
    }
    // Other notes of a paste still show as the first of them with a count.
    let reply = json!({"warning": "Preview warning", "warnings": ["Font warning"]});
    let before = app.ui.status_sets;
    app.report_command_reply_status("edit.paste", &Value::Null, &reply, before, false);
    assert_eq!(app.ui.status, crate::sysclip::pasted_with_notes(2, "Preview warning"));
}

#[cfg(test)]
#[test]
fn a_clean_played_paste_clears_only_the_previous_paste_warning() {
    use serde_json::json;

    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    let id = "actionStudio.play";
    let params = json!({"id": 1});
    let clean_paste = json!({"stepCommands": ["edit.pasteInPlace"], "results": [{}]});
    let other = json!({"stepCommands": ["shape.rectangle"], "results": [{}]});
    app.set_command_warning(id, "edit.pasteInPlace", &["Paste warning"]);
    app.clear_command_status(id, &params, &other);
    assert_eq!(app.ui.status, "Paste warning");
    app.clear_command_status(id, &params, &clean_paste);
    assert!(app.ui.status.is_empty());
    assert!(app.ui.paste_warning.is_none());

    app.set_command_warning(id, "edit.pasteInPlace", &["Paste warning"]);
    app.status("New status");
    app.clear_command_status(id, &params, &clean_paste);
    assert_eq!(app.ui.status, "New status");
}

/// A batch or a played action reports the first of its trace steps that has notes. A trace step without notes
/// is reported too, since it clears an earlier trace's message. A batch that undoes its steps reports none.
#[cfg(test)]
#[test]
fn a_batch_reports_the_notes_of_its_trace_steps() {
    use serde_json::json;

    let clean = json!({"paths": 4, "warnings": []});
    let noted = json!({"paths": 3, "warnings": ["Trace note"]});
    let other = json!({"paths": 2, "warnings": ["Not a trace"]});
    let ids = ["cut.preview", "imageTrace.make", "imageTrace.makeAndExpand"];
    let batch = |discard: bool| json!({"discard": discard, "commands": ids.map(|id| json!({"command": id}))});
    for (results, expected) in
        [([&other, &clean, &noted], Some(&noted)), ([&other, &noted, &clean], Some(&noted)), ([&other, &clean, &clean], Some(&clean))]
    {
        let reply = json!({"results": results, "stepCommands": ids});
        assert_eq!(trace_reply("command.batch", &batch(false), &reply), expected);
        assert_eq!(trace_reply("actionStudio.play", &json!({"id": 1}), &reply), expected);
        assert_eq!(trace_reply("command.batch", &batch(true), &reply), None);
    }
    assert_eq!(trace_reply("imageTrace.make", &Value::Null, &noted), Some(&noted));
    let no_trace = json!({"results": [other], "stepCommands": ["cut.preview"]});
    assert_eq!(trace_reply("actionStudio.play", &Value::Null, &no_trace), None);
}

/// A batch keeps warnings from completed commands and skips the list from `cut.preview`.
#[cfg(test)]
#[test]
fn command_status_warning_reads_listed_warnings_in_a_batch() {
    use serde_json::json;

    let preview = json!({"command": "cut.preview", "params": {}});
    let preview_result = json!({"language": "hpgl", "pathCount": 1, "warnings": ["Preview list warning"]});
    let cases = [
        (
            "file.newProfiles.applyDefaults",
            json!({"name": "Print"}),
            json!({"name": "Print", "changed": true, "warnings": ["Profile warning", "Font warning"]}),
            ["Profile warning", "Font warning"],
        ),
        (
            "cut.export",
            json!({}),
            json!({"language": "hpgl", "pathCount": 1, "warnings": ["Cut warning", "Encoding warning"]}),
            ["Cut warning", "Encoding warning"],
        ),
        (
            "file.place",
            json!({"path": "placed.eps"}),
            json!({"ids": [1], "warnings": ["Import warning", "Placement warning"]}),
            ["Import warning", "Placement warning"],
        ),
    ];
    for (id, step_params, result, expected) in cases {
        let params = json!({"commands": [preview, {"command": id, "params": step_params}]});
        let reply = json!({"results": [preview_result, result]});
        assert_eq!(command_status_warning("command.batch", &params, &reply), Some((expected.to_vec(), id)));
    }
}

#[cfg(test)]
#[test]
fn a_batch_status_keeps_a_later_font_reselection_warning() {
    use serde_json::json;

    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    let params = json!({"commands": [
        {"command": "dataset.select"},
        {"command": "text.rescanFonts"},
        {"command": "text.addFontFiles"},
        {"command": "text.useDocumentFonts"},
        {"command": "object.expand"}
    ]});
    let mut reply = json!({"results": [
        {"warning": "Data Set 1 was applied"},
        {"families": 1, "faces": 1, "warning": warning},
        {"copied": [], "warning": warning},
        {"fonts": [], "notes": ["First font note", "Second font note"], "warning": "A font selection was lost"},
        {"warning": "Unrelated later warning"}
    ]});
    let expected = vec!["Data Set 1 was applied", warning, "A font selection was lost", "First font note", "Second font note"];
    assert_eq!(command_status_warning("command.batch", &params, &reply), Some((expected.clone(), "dataset.select")));
    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    let before = app.ui.status_sets;
    app.report_command_reply_status("command.batch", &params, &reply, before, false);
    assert_eq!(app.ui.status, expected.join("; "));

    let before = app.ui.status_sets;
    app.report_command_reply_status("text.useDocumentFonts", &Value::Null, &reply["results"][3], before, false);
    assert_eq!(app.ui.status, "A font selection was lost; First font note; Second font note");
    let before = app.ui.status_sets;
    let notes_only = json!({"fonts": [], "notes": ["First font note"]});
    app.report_command_reply_status("text.useDocumentFonts", &Value::Null, &notes_only, before, false);
    assert_eq!(app.ui.status, "First font note");

    reply["warning"] = json!("Batch warning");
    let expected = vec!["Batch warning", warning, "A font selection was lost", "First font note", "Second font note"];
    assert_eq!(command_status_warning("command.batch", &params, &reply), Some((expected, "command.batch")));
}

/// The status of a batch or a playback also shows a later step's warning that pixels hidden by a color mask show:
/// once, and of discarded steps only for those that wrote a file.
#[cfg(test)]
#[test]
fn a_batch_status_keeps_a_later_lost_mask_warning() {
    use serde_json::json;
    use vectorcraft_engine::MASK_NOT_MADE;

    let ids = ["links.embed", "links.unembed", "object.expand"];
    let steps = ids.map(|id| json!({"command": id}));
    let joined = format!("{MASK_NOT_MADE}; Another warning");
    let listed = json!({"warnings": ["Other note", MASK_NOT_MADE]});
    for (first, second, third, expected) in [
        (json!({"warnings": ["Profile warning"]}), listed.clone(), json!({}), vec!["Profile warning", MASK_NOT_MADE]),
        (json!({"warnings": ["Profile warning"]}), json!({}), json!({"warning": joined}), vec!["Profile warning", MASK_NOT_MADE]),
        (json!({"warnings": ["Profile warning"]}), listed.clone(), json!({"warning": joined}), vec!["Profile warning", MASK_NOT_MADE]),
        (listed.clone(), listed, json!({}), vec!["Other note", MASK_NOT_MADE]),
        (json!({"warnings": ["Profile warning"]}), json!({"warnings": ["Other note"]}), json!({}), vec!["Profile warning"]),
    ] {
        let reply = json!({"results": [first, second, third], "stepCommands": ids});
        let status = Some((expected.clone(), "links.embed"));
        assert_eq!(command_status_warning("command.batch", &json!({"commands": steps}), &reply), status);
        assert_eq!(command_status_warning("actionStudio.play", &Value::Null, &reply), status);
        let discarded = json!({"commands": steps, "discard": true});
        let without = (vec![expected[0]], "links.embed");
        assert_eq!(command_status_warning("command.batch", &discarded, &reply), Some(without));
    }
    let reply = json!({"results": [{"warnings": [MASK_NOT_MADE]}, {}, {"warning": joined}]});
    let discarded = json!({"commands": steps, "discard": true});
    assert_eq!(command_status_warning("command.batch", &discarded, &reply), Some((vec!["Another warning"], "object.expand")));
    for id in ["document.save", "document.export", "document.serialize", "assets.export", "file.print"] {
        let writes = json!({"discard": true, "commands": [{"command": "links.unembed"}, {"command": id}]});
        for (first, expected) in
            [(json!({}), (vec![MASK_NOT_MADE], id)), (json!({"warnings": ["Other note"]}), (vec!["Other note", MASK_NOT_MADE], "links.unembed"))]
        {
            let reply = json!({"results": [first, {"warnings": [MASK_NOT_MADE]}]});
            assert_eq!(command_status_warning("command.batch", &writes, &reply), Some(expected), "{id}");
        }
    }
    // Print and exports list the warning beside others that the status bar leaves out.
    for id in ["file.print", "print.preview", "document.serialize"] {
        let batch = json!({"commands": [{"command": "links.embed"}, {"command": id}]});
        let output = json!({"warnings": ["Output note", MASK_NOT_MADE]});
        let after_another = json!({"results": [{"warnings": ["Other note"]}, output]});
        assert_eq!(command_status_warning("command.batch", &batch, &after_another), Some((vec!["Other note", MASK_NOT_MADE], "links.embed")));
        let alone = json!({"results": [{}, output]});
        assert_eq!(command_status_warning("command.batch", &batch, &alone), Some((vec![MASK_NOT_MADE], id)));
    }
    let places = json!({"discard": true, "commands": [{"command": "links.embed"}, {"command": "file.place"}]});
    let reply = json!({"results": [{"warnings": ["Other note"]}, {"warnings": [MASK_NOT_MADE]}]});
    assert_eq!(command_status_warning("command.batch", &places, &reply), Some((vec!["Other note"], "links.embed")));
}

#[cfg(test)]
#[test]
fn a_batch_status_keeps_first_step_warning_with_pending_type_reflow_warnings() {
    use serde_json::json;

    let params = json!({"commands": [
        {"command": "dataset.select"},
        {"command": "object.expand"},
        {"command": "text.rescanFonts"}
    ]});
    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    for pending in [
        &[FONT_RESELECTION][..],
        &[vectorcraft_engine::KEPT_SHAPES],
        &[vectorcraft_engine::NOT_WRAPPED_AGAIN],
        &[FONT_RESELECTION, vectorcraft_engine::KEPT_SHAPES],
    ] {
        let mut reply = json!({"warning": pending.join("; "), "results": [
            {"warning": "Data Set 1 was applied"},
            {"warning": "Unrelated later warning"},
            {"warning": pending[0]}
        ]});
        let mut expected = vec!["Data Set 1 was applied"];
        expected.extend_from_slice(pending);
        assert_eq!(command_status_warning("command.batch", &params, &reply), Some((expected.clone(), "dataset.select")));
        let before = app.ui.status_sets;
        app.report_command_reply_status("command.batch", &params, &reply, before, false);
        assert_eq!(app.ui.status, expected.join("; "));
        app.set_command_warning("command.batch", "edit.paste", &expected);
        assert_eq!(app.ui.status, expected.join("; "));

        reply["results"] = json!([{}, {}, {}]);
        assert_eq!(command_status_warning("command.batch", &params, &reply), Some((pending.to_vec(), "command.batch")));
        reply["results"][0] = json!({"warning": pending[0]});
        assert_eq!(command_status_warning("command.batch", &params, &reply), Some((pending.to_vec(), "dataset.select")));
    }
}

#[cfg(test)]
#[test]
fn command_status_warning_stays_english_until_drawn() {
    use crate::i18n::{self, Lang, LangExt};

    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default());
    let warning = "no document";
    let german = Lang::from_code("de").unwrap();
    i18n::set_current(german);
    let translated = i18n::tr(german, warning);
    assert_ne!(translated, warning);
    app.set_command_warning("object.expand", "object.expand", &[warning]);
    assert_eq!(app.ui.status, warning);
    assert_eq!(i18n::msg(&app.ui.status), translated);
    i18n::set_current(Lang::EN);
    assert_eq!(i18n::msg(&app.ui.status), warning);
}

/// A job that ends after a tool's error keeps the error in the status bar, also when the same error was there
/// when the job started.
#[cfg(test)]
#[test]
fn a_repeated_tool_error_counts_as_a_new_message() {
    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    app.fail_next_tool_choice = Some("no switch".into());
    app.select_tool("pen");
    let started = app.ui.status_sets;
    app.fail_next_tool_choice = Some("no switch".into());
    app.select_tool("pen");
    assert_eq!(app.ui.status, "no switch");
    assert!(!crate::background::status_unchanged(&app, started, ""), "the second error is a message of its own");

    let back = app.session.tool_id().to_owned();
    app.activate_tool("eyedropper", false).unwrap();
    let started = app.ui.status_sets;
    app.fail_next_tool_choice = Some("no switch".into());
    app.return_to_tool(&back);
    assert_eq!(app.ui.status, "no switch");
    assert!(!crate::background::status_unchanged(&app, started, ""), "a failed return is a message of its own");
}

#[cfg(test)]
#[test]
fn svg_source_direct_save_status_preserves_a_newer_message() {
    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    let before = app.ui.status_sets;
    app.status("Recording limit reached");
    let reply = serde_json::json!({"path":"drawing.vectorcraft","format":"vectorcraft","bytes":1});
    app.report_command_reply_status("document.save", &Value::Null, &reply, before, false);
    assert_eq!(app.ui.status, "Recording limit reached");
}

#[cfg(test)]
#[test]
fn svg_source_direct_save_status_shows_the_reply_warning() {
    let mut app = VectorcraftApp::new(Default::default(), Default::default());
    let mut reply = serde_json::json!({"path":"drawing.vectorcraft","format":"vectorcraft","bytes":1,"warning":"Preview warning"});
    let before = app.ui.status_sets;
    app.report_command_reply_status("document.save", &Value::Null, &reply, before, false);
    assert_eq!(app.ui.status, "Preview warning");

    reply["warnings"] = serde_json::json!(["Save warning"]);
    let before = app.ui.status_sets;
    app.report_command_reply_status("document.save", &Value::Null, &reply, before, false);
    assert_eq!(app.ui.status, "Preview warning; Save warning");
}

#[cfg(test)]
#[test]
fn command_status_warning_uses_mesh_details_in_direct_and_panel_replies() {
    use serde_json::json;

    let details = vec!["Profile warning; with a reason", "Skipped path"];
    let mesh = json!({"warning": details.join("; "), "warningDetails": details});
    assert_eq!(command_status_warning("object.mesh.create", &Value::Null, &mesh), Some((details.clone(), "object.mesh.create")));

    let panel = json!({"results": [{"ids": [1]}, mesh]});
    assert_eq!(command_status_warning("plugin.panelEvent", &Value::Null, &panel), Some((details, "plugin.panelEvent")));

    let legacy = json!({"warning": "Legacy warning", "warningDetails": [null, ""]});
    assert_eq!(command_status_warning("object.mesh.create", &Value::Null, &legacy), Some((vec!["Legacy warning"], "object.mesh.create")));
}

fn substitute_style_description(font: &Value) -> Option<String> {
    if font["status"] != "substitute" {
        return None;
    }
    let family = font["family"].as_str()?;
    let style = font["style"].as_str()?;
    let resolved_family = font["resolved"]["family"].as_str()?;
    let resolved_style = font["resolved"]["style"].as_str()?;
    Some(format!("{family} {style} is drawn in {resolved_family} {resolved_style}"))
}

fn substitute_warnings(fonts: &[Value], styles: &[(String, String)]) -> Vec<String> {
    let mut missing = std::collections::BTreeMap::<Option<(&str, &str)>, Vec<&str>>::new();
    let mut live_styles = Vec::new();
    for font in fonts.iter().filter(|font| {
        styles.iter().any(|(family, style)| {
            font["family"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(family))
                && font["style"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(style))
        })
    }) {
        match font["status"].as_str() {
            Some("missing") => {
                if let Some(family) = font["family"].as_str() {
                    let resolved = font["resolved"]["family"].as_str().zip(font["resolved"]["style"].as_str());
                    missing.entry(resolved).or_default().push(family);
                }
            }
            Some("substitute") => {
                if let Some(description) = substitute_style_description(font) {
                    live_styles.push(description);
                }
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    for (resolved, mut families) in missing {
        families.sort();
        families.dedup();
        parts.push(match resolved {
            Some((family, style)) => format!(
                "fonts that aren't available are drawn in the fallback font, {family} {style}: {} (install them, or replace them with Find Font)",
                families.join(", ")
            ),
            None => format!("fonts that aren't available: {} (install them, or replace them with Find Font)", families.join(", ")),
        });
    }
    live_styles.sort();
    live_styles.dedup();
    if !live_styles.is_empty() {
        parts.push(format!(
            "font styles that aren't available are drawn in the closest style: {} (pick a style the family has)",
            live_styles.join(", ")
        ));
    }
    parts
}

#[cfg(test)]
#[test]
fn substitute_warnings_follow_current_font_inventory() {
    let styles = vec![("Source Sans 3".to_string(), "Black Wide".to_string())];
    let replaced_face = serde_json::json!([{
        "family": "Source Sans 3", "style": "Black Wide", "status": "substitute",
        "resolved": {"family": "Inter", "style": "Bold"}
    }]);
    assert_eq!(
        substitute_warnings(replaced_face.as_array().unwrap(), &styles),
        vec![
            "font styles that aren't available are drawn in the closest style: Source Sans 3 Black Wide is drawn in Inter Bold (pick a style the family has)"
        ]
    );
    let removed_family = serde_json::json!([{
        "family": "Source Sans 3", "style": "Black Wide", "status": "missing",
        "resolved": {"family": "Liberation Sans", "style": "Bold Italic"}
    }]);
    assert_eq!(
        substitute_warnings(removed_family.as_array().unwrap(), &styles),
        vec![
            "fonts that aren't available are drawn in the fallback font, Liberation Sans Bold Italic: Source Sans 3 (install them, or replace them with Find Font)"
        ]
    );
    let styles = [
        ("Arial", "Bold"),
        ("Arial", "Italic"),
        ("Times New Roman", "Regular"),
        ("Helvetica", "Bold"),
        ("Unknown Family", "Regular"),
        ("Inter", "Black Wide"),
    ]
    .map(|(family, style)| (family.to_string(), style.to_string()));
    let mixed = serde_json::json!([
        {"family": "arial", "style": "bold", "status": "missing", "resolved": {"family": "Liberation Sans", "style": "Bold"}},
        {"family": "Arial", "style": "Italic", "status": "missing", "resolved": {"family": "Liberation Sans", "style": "Italic"}},
        {"family": "Times New Roman", "style": "Regular", "status": "missing", "resolved": {"family": "Liberation Serif", "style": "Regular"}},
        {"family": "Helvetica", "style": "Bold", "status": "missing", "resolved": {"family": "Liberation Sans", "style": "Bold"}},
        {"family": "Unknown Family", "style": "Regular", "status": "missing", "resolved": {"family": "Source Sans 3", "style": "Regular"}},
        {"family": "Inter", "style": "Black Wide", "status": "substitute", "resolved": {"family": "Inter", "style": "Bold"}},
        {"family": "Arial", "style": "Regular", "status": "missing", "resolved": {"family": "Liberation Sans", "style": "Regular"}},
        {"family": "Untracked", "style": "Regular", "status": "missing", "resolved": {"family": "Source Sans 3", "style": "Regular"}}
    ]);
    assert_eq!(
        substitute_warnings(mixed.as_array().unwrap(), &styles),
        vec![
            "fonts that aren't available are drawn in the fallback font, Liberation Sans Bold: Helvetica, arial (install them, or replace them with Find Font)",
            "fonts that aren't available are drawn in the fallback font, Liberation Sans Italic: Arial (install them, or replace them with Find Font)",
            "fonts that aren't available are drawn in the fallback font, Liberation Serif Regular: Times New Roman (install them, or replace them with Find Font)",
            "fonts that aren't available are drawn in the fallback font, Source Sans 3 Regular: Unknown Family (install them, or replace them with Find Font)",
            "font styles that aren't available are drawn in the closest style: Inter Black Wide is drawn in Inter Bold (pick a style the family has)"
        ]
    );
    for resolved in [Value::Null, serde_json::json!({"family": "Source Sans 3"}), serde_json::json!({"style": "Regular"})] {
        let fonts = [serde_json::json!({"family": "Arial", "style": "Bold", "status": "missing", "resolved": resolved})];
        assert_eq!(substitute_warnings(&fonts, &styles), vec!["fonts that aren't available: Arial (install them, or replace them with Find Font)"]);
    }
    let restored = [serde_json::json!({"family": "Arial", "style": "Bold", "status": "exact", "resolved": {"family": "Arial", "style": "Bold"}})];
    assert!(substitute_warnings(&restored, &styles).is_empty());
    assert!(substitute_warnings(&[], &styles).is_empty());
}

impl VectorcraftApp {
    /// Run a UI or engine command by id. While the Home screen covers the active document, a command that changes that
    /// document closes the Home screen, so the document shows with the change.
    pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        self.run_command(id, params, false)
    }

    /// Run a command and discard its journal entry: an export for a browser download, or a font scan that nobody chose.
    pub(crate) fn run_for_download(&mut self, id: &str, params: Value) -> Result<Value, String> {
        self.run_command(id, params, true)
    }

    /// Before command `id` writes the document out, or opens the dialog that does: type laid out
    /// while the installed fonts were still being read is laid out in them. Lookups wait for them
    /// until the guard is dropped.
    pub(crate) fn finish_fonts_for(&mut self, id: &str) -> Result<Option<vectorcraft_text::FontWaitGuard>, String> {
        if !vectorcraft_engine::writes_artwork(id) {
            return Ok(None);
        }
        self.session.finish_fonts().map_err(|e| e.to_string())?;
        Ok(Some(vectorcraft_text::FontWait::current().waiting().enter()))
    }

    /// Refuses command `id` before it runs: the status bar shows `error`, as it does for an engine command that
    /// fails, also when the caller drops the result.
    fn refuse(&mut self, id: &str, error: String) -> Result<Value, String> {
        self.set_command_error(id, &error);
        Err(error)
    }

    fn run_command(&mut self, id: &str, params: Value, for_download: bool) -> Result<Value, String> {
        let _fonts = match self.finish_fonts_for(id) {
            Ok(fonts) => fonts,
            Err(e) => return self.refuse(id, e),
        };
        if self.font_preview_owner.is_some() {
            if matches!(id, "edit.clear" | "edit.paste" | "edit.pasteWithoutFormatting") && self.session.tool_wants_text() {
                panels::character::check_panel_preview_text_range(self)?;
            }
            let dismiss = match id {
                "edit.cut" if self.session.tool_wants_text() => false,
                "document.find" | "art.find" => vectorcraft_engine::find_selects(id, &params),
                // The font menu can resize its own sample rows while a preview is active.
                "prefs.set" if params.get("key").and_then(Value::as_str) == Some("fontPreviewSize") => false,
                _ => {
                    vectorcraft_engine::waits_for_tool_edit(id)
                        || matches!(id, "edit.undo" | "edit.redo" | "tool.select")
                        || id.starts_with("select.")
                        || id.starts_with("file.")
                }
            };
            if dismiss {
                crate::font_menu::dismiss_preview(self);
            }
        }
        // A plug-in run that holds the documents (the web's worker runs of a filter that calls
        // commands) lets only its Cancel through, and the `plugin.run` that applies its output.
        if crate::plugin_runs::holds_documents(self) && id != "plugin.cancelRuns" && !self.session.plugin_calls_end_with(id) {
            return self.refuse(id, vectorcraft_engine::EngineError::PluginBusy.to_string());
        }
        // On the web a plug-in command runs in a worker ([`crate::plugin_runs`]).
        if crate::plugin_runs::routes(self, id) {
            return crate::plugin_runs::start_command(self, id, params).or_else(|e| self.refuse(id, e));
        }
        self.beacon.command(id);
        let touch_workspace = self.session.prefs.touch_workspace;
        // A `prefs.reset` that ran straight on the session applies before this command can switch workspaces.
        crate::prefs_dialog::apply_prefs_resets(self);
        // As does an export preset's deletion, before this command can apply a preset saved under its name.
        panels::asset_export::drop_deleted_presets(self);
        let guard = crate::addons::dialogs::artboard_deletion_guard(self);
        let previous_guard = std::mem::replace(&mut self.session.artboard_deletion_guard, guard);
        let saving_draft = (id == "file.save" || fileio::SaveMode::of(id).is_some())
            && self.session.active().is_some_and(|doc| self.ui.svg_source_editor.dirty_for(doc.uid));
        let status_sets = self.ui.status_sets;
        // A tool interaction can change the stops between commands, and this command may change them again.
        panels::tabs::retire_replaced_pick(self);
        panels::links::drop_stale_picks(self);
        panels::three_d::drop_stale_pick(self);
        // A command that changes the document the Home screen covers (a panel's or the toolbar's control, an agent)
        // shows the document again.
        let covered = menus::covered_document(self);
        let cleared_picks = (id == "command.batch").then(|| panels::tabs::picks_batch_clears(self, &params));
        let mut ended = Vec::new();
        let result = self.run_now(id, params, for_download, saving_draft, &mut ended);
        // A refused command changed no setting, so the keys that are still down keep inverting theirs.
        crate::shortcuts::switches::after_command(self, &ended, result.is_err());
        self.note_clipboard_import();
        menus::reveal_changed(self, covered);
        if let Some(cleared) = cleared_picks.filter(|_| result.is_ok()) {
            panels::tabs::retire_picks(self, cleared);
        }
        panels::tabs::retire_replaced_pick(self);
        panels::links::drop_stale_picks(self);
        panels::three_d::drop_stale_pick(self);
        panels::color::forget_passed_view(self);
        if saving_draft
            && (id == "document.save" || self.ui.status_sets == status_sets)
            && let Err(e) = &result
        {
            self.set_command_error(id, e);
        }
        panels::gradient::retire_selected_location_scrub(self);
        self.session.artboard_deletion_guard = previous_guard;
        crate::prefs_dialog::apply_prefs_resets(self);
        if id == "prefs.import" && result.is_ok() {
            crate::prefs_dialog::imported(self, touch_workspace);
        }
        panels::asset_export::drop_deleted_presets(self);
        if let Ok(r) = &result {
            crate::plugin_runs::show_notice(self, id, r);
        }
        // A reveal requested inside a dock pass takes effect after that pass finishes.
        if id != "window.focusSelectionProperties" {
            crate::panels::properties::cancel_inactive_focus(self);
        }
        placing::settle_swatch_paste(self);
        dialogs::color_picker::follow_swatch_renames(self);
        result
    }

    /// [`Self::run`] for saved steps (an action's): keys their commands no longer read are taken,
    /// as [`vectorcraft_engine::Session::replay`] takes them, so an action recorded by an older
    /// version still plays.
    pub fn replay(&mut self, id: &str, params: Value) -> Result<Value, String> {
        let outer = self.session.set_replaying(true);
        let result = self.run(id, params);
        self.session.set_replaying(outer);
        result
    }

    /// A command that waits for the edit the tool computes on another thread and the input held
    /// for it waits before the app adds the view's active artboard to its params: a held press
    /// may change it. The app's own commands (its dialogs, panels and view) wait too, except the
    /// History panel's Add Bookmark, which applies the edit itself after it checks that it can run.
    pub(crate) fn wait_for_tool_edit(&mut self, id: &str) {
        let ui_command = vectorcraft_engine::find_command(id).is_none() && id != "ui.history.addBookmark";
        if (ui_command || vectorcraft_engine::waits_for_tool_edit(id)) && self.session.tool_waiting() {
            let r = self.session.finish_tool_edit();
            canvas::apply_requests(self, r);
        }
    }

    /// Add Artboard Guides (Object › Plug-ins › Arrange Tools), Paste in place, in front and in
    /// back (#693), Select › All on Active Artboard (#1006), and Align, Distribute Objects and
    /// Distribute Spacing with Align to Artboard, and Edit Symbol from the Symbols panel act on the
    /// active artboard, the view's, which the app adds to command `id`'s `params` as `artboard`. A
    /// batch passes it on to those steps, and so does a panel plug-in's event to the batch its
    /// answer runs. While the Artboard tool has several artboards
    /// selected, the paste commands get those as `artboards` instead, and paste a copy on each; in a
    /// document without artboards they get neither.
    fn add_active_artboard(&self, id: &str, params: &mut Value) {
        let paste = matches!(id, "edit.pasteInPlace" | "edit.pasteInFront" | "edit.pasteInBack");
        let clipboard_command = paste || matches!(id, "edit.copy" | "edit.cut");
        // A batch with `discard: true` runs its steps with the params they were journaled with.
        if (vectorcraft_engine::ON_ACTIVE_ARTBOARD.contains(&id) || matches!(id, "command.batch" | "plugin.panelEvent"))
            && !(id == "command.batch" && params["discard"] == true)
            && params.get("artboard").is_none()
            && !(paste && params.get("artboards").is_some())
            && self.view().is_some()
            && let Some(n) = self.session.active().map(|d| d.doc.artboards.len()).filter(|n| *n > 0 || !clipboard_command)
            && let Some(p) = params.as_object_mut()
        {
            let picked = panels::artboards::picked(self, n);
            if paste && picked.len() > 1 {
                p.insert("artboards".into(), serde_json::json!(picked));
            } else {
                p.insert("artboard".into(), serde_json::json!(panels::artboards::selected(self, n)));
            }
        }
    }

    fn execute_engine_command(&mut self, id: &str, params: &Value, for_download: bool) -> Result<Value, String> {
        let at = self.session.journal.len();
        let result = crate::print::execute_listing_printers(self, id, params);
        #[cfg(not(target_arch = "wasm32"))]
        if id == "text.rescanFonts" && result.is_ok() {
            self.fonts_panel.command_scanned();
        }
        // Remove the provisional entry before counting recorded steps.
        if for_download && result.is_ok() {
            let _ = self.session.take_back_journaled(at, id);
        }
        panels::actions::after_recorded_command(self, result)
    }

    /// [`Self::run_command`]'s work. `ended` receives the held shortcuts that end for the command.
    fn run_now(&mut self, id: &str, params: Value, for_download: bool, saving_draft: bool, ended: &mut Vec<String>) -> Result<Value, String> {
        self.run_count = self.run_count.wrapping_add(1);
        // Save validates its parameters before it can apply a draft. In debug builds, validate
        // the app's other calls here too (#1442); in other builds, and for saved
        // steps, which keep their historical keys, only the files they name.
        if let Err(e) = menus::check_call(&self.session, id, &params, cfg!(debug_assertions) || saving_draft) {
            if id == "file.newProfiles.applyDefaults" {
                self.set_profile_defaults_status(&e);
            }
            return Err(e);
        }
        *ended = crate::shortcuts::switches::before_command(self, id, &params);
        if !vectorcraft_engine::only_finds(id, &params) {
            self.wait_for_tool_edit(id);
        }
        // A `.ai` file a command writes (a save, an export, a timestamped copy, a batch's save) names
        // the view's active artboard.
        if !self.addon_dialogs.using_opening_artboard {
            io::remember_active_artboard(self);
        }
        panels::swatches::remember_selection(self);
        let artboards = self.artboard_tool_state();
        if let Some(r) = menus::run_ui_command(self, id, &params) {
            self.ui.recording_base = None;
            self.follow_artboard_tool(artboards);
            return r;
        }
        let mut params = params;
        self.add_active_artboard(id, &mut params);
        // A script's `app.doScript` plays the Actions panel's actions.
        panels::actions::add_script_actions(self, id, &mut params);
        // Edit Symbol from the Symbols panel in a document without artboards centers the symbol's
        // art in the view, whose center the app passes as `viewCenter`, to a batch's symbol.edit
        // steps too.
        if matches!(id, "symbol.edit" | "command.batch")
            && let Some(c) = self.view().map(|v| v.center)
        {
            let fill = |p: &mut serde_json::Value| {
                if let Some(p) = p.as_object_mut() {
                    p.entry("viewCenter").or_insert(serde_json::json!([c.x, c.y]));
                }
            };
            if id == "symbol.edit" {
                fill(&mut params);
            } else if let Some(serde_json::Value::Array(steps)) = params.get_mut("commands") {
                for step in steps {
                    if step.get("command").and_then(serde_json::Value::as_str) == Some("symbol.edit")
                        && let Some(step) = step.as_object_mut()
                    {
                        fill(step.entry("params").or_insert_with(|| serde_json::json!({})));
                    }
                }
            }
        }
        // Object › Artboards › Fit to Artwork Bounds resizes the selected artboards (the Artboard
        // tool's, else the active one), which the app passes as its `indices`, and Fit to Selected
        // Art resizes the active artboard, which the app passes as its `index`.
        if vectorcraft_engine::FIT_ACTIVE_ARTBOARD.contains(&id)
            && params.get("index").is_none()
            && params.get("indices").is_none()
            && self.view().is_some()
            && let Some(n) = self.session.active().map(|d| d.doc.artboards.len())
            && let Some(p) = params.as_object_mut()
        {
            if id == "artboard.fitToArt" {
                p.insert("indices".into(), serde_json::json!(panels::artboards::picked(self, n)));
            } else {
                p.insert("index".into(), serde_json::json!(panels::artboards::selected(self, n)));
            }
        }
        if id.starts_with("edit.paste") {
            // Paste (also without formatting) goes to the centre of the view.
            if matches!(id, "edit.paste" | "edit.pasteWithoutFormatting")
                && ["center", "dx", "dy"].iter().all(|k| params.get(k).is_none())
                && let Some(c) = self.view().filter(|v| v.fitted).map(|v| v.center)
                && let Some(p) = params.as_object_mut()
            {
                p.insert("center".into(), serde_json::json!([c.x, c.y]));
            }
            // A Paste the user gives decodes a bitmap off the UI thread ([`placing::adopt_for_paste`]),
            // and runs with these params once it is decoded.
            match placing::adopt_for_paste(self, id, &params) {
                Err(e) => return self.refuse(id, e),
                Ok(Some(started)) => return Ok(started),
                Ok(None) => {}
            }
            // Edit › Color Settings' Ask When Pasting, then any swatch conflict.
            if let Some(r) = dialogs::profile_mismatch::ask_paste(self, id, &params) {
                return r;
            }
            if let Some(r) = dialogs::swatch_conflict::ask(self, id, &params) {
                return r;
            }
        }
        // A drag from another document asks as Paste does (its swatches are always added).
        if id == dialogs::profile_mismatch::DROP
            && let Some(r) = dialogs::profile_mismatch::ask_paste(self, id, &params)
        {
            return r;
        }
        // Native files carry the view they reopen at.
        if fileio::SaveMode::of(id).is_some() {
            io::remember_view(self);
        }
        // While an action records, a command that the recording would keep as a step runs only
        // when the step fits in the action.
        if !for_download && let Err(e) = panels::actions::before_recorded_command(self, id, &params) {
            self.set_command_error(id, &e);
            return Err(e);
        }
        // It waits for running saves, so the session gets the files of those still running after it.
        io::own_file::before_engine_command(self, id);
        io::save::tell_saving_files(self);
        let draft_note = if id == "document.save" {
            let note = panels::svg_source::prepare_for_save(self, |session| {
                let plan = fileio::save_plan(session, fileio::SaveMode::Save, &params)?;
                plan.validate(session)?;
                fileio::check_not_open_elsewhere(session, &plan)
            })
            .map_err(|error| error.to_string())?;
            if !for_download && let Err(e) = panels::actions::before_recorded_command(self, id, &params) {
                self.set_command_error(id, &e);
                return Err(e);
            }
            note
        } else {
            None
        };
        let spot_base = panels::color_guide::before_command(self);
        let plugins_before = dialogs::plugin::before_command();
        let status_sets = self.ui.status_sets;
        let mut r = self.execute_engine_command(id, &params, for_download);
        // Also when the command failed: a batch's earlier step may have saved.
        io::save::engine_saves(self);
        let omitted_draft = draft_note.is_some();
        if let (Some(note), Ok(reply)) = (draft_note, &mut r) {
            io::prepend_save_note(reply, note);
        }
        if r.is_ok()
            && let Some(op) = completed_pathfinder_operation(id, &params)
        {
            self.last_pathfinder = Some(op.to_string());
        }
        // A filter plug-in run becomes Object › Plug-ins › Apply Last Filter.
        dialogs::plugin::after_command(self, id, &params, &r, plugins_before);
        let copied = r.as_ref().is_ok_and(|v| self.publish_copy(id, v));
        self.sync_views();
        self.refresh_replace_font_warning(false);
        // File › Revert replaces the document in its tab, keeps the tab's view and starts the tool afresh.
        self.follow_artboard_tool(artboards);
        match &r {
            Err(e) => self.set_command_error(id, e),
            Ok(v) => {
                // A warning of the reply or of one of its steps takes the place of these notes below.
                if let Some(traced) = trace_reply(id, &params, v) {
                    self.show_trace_notes(traced);
                }
                // A renamed spot color swatch stays the Color Guide's base; a deleted one ends the link.
                panels::color_guide::after_command(self, id, &params, v, spot_base);
                // A renamed color group stays selected in the Swatches panel, and the rows dragged
                // from its list are checked against what the command left.
                panels::swatches::after_command(self, id, &params, v);
                panels::swatches::follow_drag(self);
                if id == "file.new" {
                    self.status("");
                    // New Document's Pixel preview mode (Overprint Preview is the engine's).
                    if v["previewMode"] == "pixel" {
                        // A preset can supply Pixel Preview without an explicit mode in the request.
                        crate::shortcuts::switches::end_views(self, &["view.pixelPreview"]);
                        self.ui.view.pixel_preview = true;
                    }
                }
                self.clear_command_status(id, &params, v);
                self.note_applied_font(id, &params, v);
                if id == "text.replaceFont" {
                    self.update_replace_font_status(&params, v);
                }
                // A command's warning (Rasterize's when an image couldn't be decoded) shows in the
                // status bar, as a tool preview's does. Batches and panel events return their
                // commands' warnings in the step results; keep a font refresh's request to reselect too.
                self.report_command_reply_status(id, &params, v, status_sets, omitted_draft);
            }
        }
        // The message the Copy or Cut leaves is the one its clipboard formats' notes may replace.
        if copied {
            self.clipboard_publishing.ran_with_status(&self.ui);
        }
        r
    }

    fn report_command_reply_status(&mut self, id: &str, params: &Value, reply: &Value, status_sets: u64, omitted_draft: bool) {
        let saved = id == "document.save" && reply["bytes"].is_u64();
        if saved
            && reply["format"] != "template"
            && let Some(path) = reply["path"].as_str().filter(|path| !path.is_empty())
        {
            // A recording can report its own status while the save is completing.
            if self.ui.status_sets != status_sets {
                return;
            }
            // The command warning also reports a singular warning alongside the save's notes.
            if !reply["warning"].is_string() {
                io::report_saved(self, path, reply);
                self.ui.svg_source_save_warning = omitted_draft.then(|| (self.ui.status.clone(), self.ui.status_sets));
                return;
            }
        }
        if let Some((warnings, source_id)) = command_status_warning(id, params, reply) {
            self.set_command_warning(id, source_id, &warnings);
            if saved {
                self.ui.svg_source_save_warning = omitted_draft.then(|| (self.ui.status.clone(), self.ui.status_sets));
            }
        } else if saved {
            let left = self.ui.svg_source_save_warning.take();
            io::clear_notes_left(self, left);
        } else if id == crate::addons::pathtools::CLOSEST_DISTANCE {
            crate::addons::pathtools::report_closest_distance(self, reply);
        }
    }

    /// After a Copy or Cut `id` that ran, or a script run to its end (`reply` without `running`)
    /// that reports `copied`: offer what it copied to other apps ([`Self::publish_clipboard`]) →
    /// whether it did.
    fn publish_copy(&mut self, id: &str, reply: &Value) -> bool {
        let copy = matches!(id, "edit.copy" | "edit.cut" | "artboard.copy" | "artboard.cut") || (id == "script.run" && reply["copied"] == true);
        if copy {
            self.publish_clipboard(matches!(id, "edit.cut" | "artboard.cut"));
        }
        copy
    }

    /// Image Trace's notes in `reply` (a large image traces more slowly, or was scaled down): the
    /// first of them and how many there are, with the rest for the message's hover. A trace that
    /// made no paths shows its first note as it is. Without notes, the message an earlier trace's
    /// notes left is cleared while nothing has set the status since, and any other message stays.
    fn show_trace_notes(&mut self, reply: &Value) {
        let notes = io::notes_of(reply);
        let left = self.trace_runs.notes_status.take();
        let Some(first) = notes.first() else {
            io::clear_notes_left(self, left);
            return;
        };
        let status = match reply["paths"].as_u64() {
            Some(0) => first.clone(),
            _ => crate::trace_runs::traced_with_notes(notes.len(), first),
        };
        io::show_with_notes(self, status, notes);
        self.trace_runs.notes_status = Some((self.ui.status.clone(), self.ui.status_sets));
    }

    /// Choosing or stepping to a data set clears the status bar before the reply's `warning` appears if no object is
    /// bound to a variable the data set has a value for. A successful Use Profile Defaults run clears the previous
    /// run's warning or error if the status bar still shows it, and a paste, also one in a batch, the message of an
    /// earlier paste's warnings.
    fn clear_command_status(&mut self, id: &str, params: &Value, reply: &Value) {
        match id {
            _ if pastes(id, params, reply) => {
                let left = self.ui.paste_warning.take();
                io::clear_notes_left(self, left);
            }
            "dataset.select" | "dataset.next" | "dataset.prev" => self.status(""),
            "file.newProfiles.applyDefaults" => {
                let left = self.ui.profile_defaults_warning.take();
                io::clear_notes_left(self, left);
            }
            _ => {}
        }
    }

    fn set_profile_defaults_status(&mut self, message: &str) {
        self.status(message);
        self.ui.profile_defaults_warning = Some((self.ui.status.clone(), self.ui.status_sets));
    }

    /// Shows the error in the status bar unless an overwrite question is pending.
    /// Records multiline font command errors separately for translation.
    pub(super) fn set_command_error(&mut self, id: &str, error: &str) {
        if fileio::asks_about_taken() {
            return;
        }
        if id == "file.newProfiles.applyDefaults" {
            self.set_profile_defaults_status(error);
        } else {
            self.ui.status = error.to_string();
            // The bar translates the sentence of the error apart from the glyph or character on its detail line.
            let detailed = error.contains('\n') && crate::font_studio::is_font_command(id);
            self.ui.status_font_error = detailed.then(|| (error.to_owned(), error.to_owned()));
            // New also when it repeats the message from before the work in progress.
            self.ui.status_before_work = None;
            crate::start_notices::error_shown(&mut self.ui);
            self.ui.profile_defaults_warning = None;
            if id == "script.run" {
                crate::script_runs::keep_failure_name(self);
            }
        }
    }

    fn set_command_warning(&mut self, id: &str, source_id: &str, warnings: &[&str]) {
        // Paste shows the first note and a count, with the rest on hover. Type reflow warnings stay in sight.
        let paste = source_id.starts_with("edit.paste");
        if paste
            && !warnings.iter().copied().any(holds_type_reflow_warning)
            && let [first, _, ..] = warnings
        {
            let notes = warnings.iter().map(|note| (*note).to_owned()).collect();
            io::show_with_notes(self, crate::sysclip::pasted_with_notes(warnings.len(), first), notes);
        } else {
            self.status_with_command_warnings(warnings);
        }
        self.ui.paste_warning = paste.then(|| (self.ui.status.clone(), self.ui.status_sets));
        self.ui.profile_defaults_warning = (source_id == "file.newProfiles.applyDefaults").then(|| (self.ui.status.clone(), self.ui.status_sets));
        if id != "text.replaceFont" {
            self.ui.replace_font_warning = None;
        }
    }

    fn update_replace_font_status(&mut self, params: &Value, result: &Value) {
        if let Some(warning) = result.get("warning").and_then(Value::as_str) {
            let Some((document_uid, revision)) = self.session.active().map(|doc| (doc.uid, doc.revision)) else {
                return;
            };
            let styles = self
                .session
                .execute("text.fonts", &serde_json::json!({}))
                .ok()
                .and_then(|value| value.as_array().cloned())
                .map(|fonts| {
                    fonts
                        .iter()
                        .filter_map(|font| {
                            let description = substitute_style_description(font)?;
                            if !warning.contains(&description) {
                                return None;
                            }
                            Some((font["family"].as_str()?.to_string(), font["style"].as_str()?.to_string()))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let selection: Option<Vec<u64>> = (params["selectionOnly"] == true)
                .then(|| self.session.active().map(|doc| doc.selection.objects.iter().map(|id| id.0).collect()).unwrap_or_default());
            self.ui.replace_font_warning =
                Some(ReplaceFontWarning { document_uid, revision, request: params.clone(), selection, text: warning.to_string(), styles });
            return;
        }
        self.refresh_replace_font_warning(true);
    }

    pub(super) fn refresh_replace_font_warning(&mut self, force: bool) {
        const SKIPPED: &str = "some text is hidden or locked, so its font wasn't replaced";
        let Some(previous) = self.ui.replace_font_warning.as_ref() else {
            return;
        };
        let Some(revision) = self.session.active().filter(|doc| doc.uid == previous.document_uid).map(|doc| doc.revision) else {
            return;
        };
        if (!force && revision == previous.revision) || previous.text != self.ui.status {
            return;
        }
        let had_skipped = self.ui.status.starts_with(SKIPPED);
        let had_style = !previous.styles.is_empty();
        if !had_skipped && !had_style {
            return;
        }
        let scoped_selection = previous.selection.as_ref().map(|selected| selected.iter().copied().map(vectorcraft_doc::NodeId).collect::<Vec<_>>());
        let skipped_remains = if had_skipped {
            self.session.skipped_font_ids(&previous.request, scoped_selection.as_deref()).is_ok_and(|ids| !ids.is_empty())
        } else {
            false
        };
        let font_warnings = if had_style {
            let Some(fonts) = self.session.font_inventory(scoped_selection.as_deref()).ok().and_then(|value| value.as_array().cloned()) else {
                return;
            };
            substitute_warnings(&fonts, &previous.styles)
        } else {
            Vec::new()
        };
        let mut parts = Vec::new();
        if skipped_remains {
            parts.push(SKIPPED.to_string());
        }
        parts.extend(font_warnings);
        self.ui.status = parts.join("; ");
        // The status bar translates each part by itself, as it does a command's own warnings.
        self.ui.status_command_warnings = (parts.len() > 1).then(|| (self.ui.status.clone(), parts));
        if self.ui.status.is_empty() {
            self.ui.replace_font_warning = None;
        } else if let Some(warning) = &mut self.ui.replace_font_warning {
            warning.revision = revision;
            warning.text.clone_from(&self.ui.status);
        }
    }

    /// Select a tool (also used by the toolbar and shortcuts). A choice that fails shows its error
    /// in the status bar.
    pub fn select_tool(&mut self, id: &str) {
        if let Err(e) = self.try_select_tool(id) {
            self.status(e);
        }
    }

    /// Select a tool for a command ([`Self::select_tool`]): a choice that fails returns its error,
    /// and the tool remembered for the toolbar group and for the Touch workspace's drawing mode
    /// stays as it was.
    pub(crate) fn try_select_tool(&mut self, id: &str) -> Result<(), String> {
        let back = self.ui.brush_key_color_pick.as_ref().map(|pick| pick.back.clone());
        crate::dialogs::brush_art_options::end_key_color_pick(self, false);
        // The tip of a pen whose eraser end selected the Eraser doesn't undo this choice, and
        // neither does letting go of a held tool shortcut.
        self.pen_end.forget_tool();
        self.held_tool.clear();
        if let Err(error) = self.activate_tool(id, true) {
            if let Some(back) = back.filter(|_| self.session.tool_id() == "eyedropper") {
                self.return_to_tool(&back);
            }
            return Err(error);
        }
        let now = self.session.tool_id();
        if crate::touch::is_drawing_tool(now) {
            self.ui.touch_drawing_tool = Some(now.to_string());
        }
        // Selecting the Quick Pen tool shows its toolbar, even after Hide Toolbar.
        if now == vectorcraft_tools::quickpen::ID {
            self.ui.quick_pen_bar = true;
        }
        Ok(())
    }

    /// Go back to tool `id` after a tool that stood in for it (the pen's eraser end, [`stylus`]):
    /// a perspective grid hidden meanwhile stays hidden. The Selection tool comes back in place of the
    /// tool of a plug-in that was removed meanwhile. A switch that fails shows its error in the status
    /// bar.
    pub(crate) fn return_to_tool(&mut self, id: &str) {
        let gone = vectorcraft_tools::plugin_tool::plugin_id(id).is_some() && vectorcraft_tools::tool_info(id).is_none();
        let id = if gone { "selection" } else { id };
        if let Err(e) = self.activate_tool(id, false) {
            self.status(e);
        }
    }

    /// Make tool `id` active: chosen afresh (`fresh`, [`vectorcraft_engine::Session::select_tool`]),
    /// or back from a tool that stood in for it ([`vectorcraft_engine::Session::switch_tool`]).
    /// The toolbar group remembers `id` only when the switch succeeds.
    fn activate_tool(&mut self, id: &str, fresh: bool) -> Result<(), String> {
        let v = self.view_info();
        let before = self.session.tool_id();
        #[cfg(any(test, feature = "testing"))]
        let failed = self.fail_next_tool_choice.take();
        #[cfg(not(any(test, feature = "testing")))]
        let failed: Option<String> = None;
        let switched = match failed {
            Some(e) => Err(e),
            None if fresh => self.session.select_tool(id, v).map_err(|e| e.to_string()),
            None => self.session.switch_tool(id, v).map_err(|e| e.to_string()),
        };
        if before != self.session.tool_id() {
            // A control gesture cannot resume after another tool has owned the pointer.
            self.control_rotate_press = None;
        }
        // A newly chosen Artboard tool starts on the active artboard (the view's).
        if before != "artboard"
            && self.session.tool_id() == "artboard"
            && let Some(n) = self.session.active().map(|d| d.doc.artboards.len())
        {
            panels::artboards::select(self, panels::artboards::selected(self, n));
        }
        switched?;
        crate::panels::image_trace::cancel_ignore_sampler(self, false);
        if let Some(g) = vectorcraft_tools::catalog::group_of(id)
            && let Some(slot) = self.ui.group_tool.get_mut(g)
        {
            *slot = id.to_string();
        }
        Ok(())
    }

    /// Show a transient status message.
    pub fn status(&mut self, s: impl Into<String>) {
        self.ui.status = s.into();
        self.ui.status_command_warnings = None;
        self.ui.status_print_parts = None;
        self.ui.status_reveal_error = None;
        self.ui.status_font_error = None;
        self.ui.status_sets = self.ui.status_sets.wrapping_add(1);
    }

    /// Keep the warning boundaries for localization when the status bar draws.
    pub(crate) fn status_with_command_warnings(&mut self, warnings: &[&str]) {
        self.status(warnings.join("; "));
        if warnings.len() > 1 {
            self.ui.status_command_warnings = Some((self.ui.status.clone(), warnings.iter().map(|note| (*note).to_owned()).collect()));
        }
    }

    /// Show `notice` before the message the status bar shows now, so a start with several notices keeps all of them.
    /// The status bar cuts a line that does not fit at its end and shows the whole of it on hover. Only the message's
    /// text is kept, without the list of notes a save, an open or a script gave with it.
    pub fn status_first(&mut self, notice: impl Into<String>) {
        let mut notices = self.status_parts();
        notices.insert(0, notice.into());
        self.status_with_command_warnings(&notices.iter().map(String::as_str).collect::<Vec<_>>());
    }

    /// The notices the status bar shows now ([`Self::status_first`]), or its one message; none when it is empty.
    pub(crate) fn status_parts(&self) -> Vec<String> {
        match &self.ui.status_command_warnings {
            Some((status, notices)) if *status == self.ui.status => notices.clone(),
            _ if self.ui.status.is_empty() => Vec::new(),
            _ => vec![self.ui.status.clone()],
        }
    }

    /// Begin the interaction a dialog or a panel previews on. Typing in progress is kept as its own
    /// undo step first, and the warning of the preview that keeping it applied shows in the status
    /// bar, as it does when a tool's drag begins. On an error no interaction begins, so the caller
    /// runs no preview.
    pub(crate) fn begin_interaction(&mut self, label: &str) -> Result<(), String> {
        let warnings = self.session.begin_interaction_warned(label).map_err(|e| e.to_string())?;
        self.show_warnings(&warnings);
        Ok(())
    }

    /// Keep typing in progress as one undo step and end the Type tool's typing session, with the
    /// typing that isn't in the document yet applied first; its warning shows in the
    /// status bar.
    pub(crate) fn keep_typing(&mut self) -> Result<(), String> {
        let warnings = self.session.keep_typing().map_err(|e| e.to_string())?;
        self.show_warnings(&warnings);
        Ok(())
    }

    /// Show any warnings together in the status bar.
    pub(crate) fn show_warnings(&mut self, warnings: &[String]) {
        if !warnings.is_empty() {
            self.status_with_command_warnings(&warnings.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}

#[cfg(test)]
#[test]
fn show_warnings_keeps_each_warning_in_the_status_bar() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let warnings = ["First warning", "Second warning"].map(String::from);
    app.show_warnings(&warnings);
    assert_eq!(app.status_parts(), warnings);
    app.show_warnings(&[]);
    assert_eq!(app.status_parts(), warnings);
}
