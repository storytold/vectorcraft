//! Links panel → Placement Options: how a file read again (Relink, Update Link) takes the place of
//! the selected images: what it preserves, where it aligns in the old bounds, and whether it is
//! clipped to them. OK also applies them at once to the linked images, from the file each already
//! shows: Fit or Fill puts a stretched image back in proportion, File Dimensions at its 100% size.
//!
//! Fields: `preserve` (transforms|bounds|fileDimensions|fit|fill), `align` (0-8, row by row from
//! the top left) and `clip`. OK runs `links.placementOptions` with them and the `ids` the dialog
//! opened on (by default the selected Links rows): one undo step. A field the images differ in is
//! mixed, and OK leaves it as it is in each image until it is set. With Bounds, OK leaves `align`
//! and `clip` as they are.

// PLAN: assumed craft_ui paths for ParamDialog, ParamKind, Param, DialogFields, FieldValue, HostedParamDialog and Label.
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::dialogs::tool_options::exact_reference_param;

const KEY: &str = "placementOptions";
const OPENING: &str = "__opening";
const CMD: &str = "links.placementOptions";
/// (value, label) of each Preserve choice.
const PRESERVE: [(&str, &str); 5] = [
    ("transforms", "Transforms"),
    ("bounds", "Bounds"),
    ("fileDimensions", "File Dimensions"),
    ("fit", "Bounds (Fit Proportionally)"),
    ("fill", "Bounds (Fill Proportionally)"),
];
/// The alignment points, row by row from the top left (the reference point widget's order).
pub(crate) const ALIGN: [&str; 9] = ["topLeft", "top", "topRight", "left", "center", "right", "bottomLeft", "bottom", "bottomRight"];
/// The centre, for a name `ALIGN` does not list.
const CENTRE: usize = 4;
/// Bounds stretches the art into the old bounds: with it there is nothing to align or clip.
const BOUNDS: &str = "bounds";
/// The key without a row that holds [`BOUNDS`], which `preserve` is compared with.
const NOT_FREE: &str = "__bounds";

/// The rows. The alignment and the clip take input unless Preserve is Bounds: while it is mixed, at least one image has
/// them to set.
fn params() -> Vec<Param> {
    let options = PRESERVE.iter().map(|(value, label)| ((*value).to_owned(), Label::from(tl!(label).to_owned()))).collect();
    vec![
        Param::new("preserve", tl!("Preserve:"), ParamKind::choice(options, Some("transforms".into()))),
        exact_reference_param("align", tl!("Alignment:")).enabled_when_differs("preserve", NOT_FREE),
        Param::new("clip", tl!("Clip to Bounding Box"), ParamKind::bool(false)).enabled_when_differs("preserve", NOT_FREE),
    ]
}

/// Open Placement Options for `ids` (default: the selected Links rows).
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let active = app.session.active().ok_or("no document open")?;
    let source = (active.uid, active.reverts, active.history_restores);
    let query = p
        .get("ids")
        .filter(|ids| !ids.is_null())
        .map_or_else(|| json!({ "ids": crate::panels::links::selected_rows_of_app(app) }), |ids| json!({ "ids": ids }));
    let r = app.session.execute(CMD, &query).map_err(|e| e.to_string())?;
    // The images read: OK applies to these, whatever is selected by then.
    let ids = r["ids"].clone();
    let placement = &r["placement"];
    let align = ALIGN.iter().position(|a| Some(*a) == placement["align"].as_str()).unwrap_or(CENTRE);
    let mut fields = DialogFields::from_pairs([
        ("preserve", FieldValue::Text(placement["preserve"].as_str().unwrap_or("transforms").to_owned())),
        ("align", FieldValue::Int(align as i64)),
        ("clip", FieldValue::Bool(placement["clip"].as_bool().unwrap_or(false))),
    ]);
    for option in r["mixed"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        fields.set_mixed(option);
    }
    fields.set(NOT_FREE, FieldValue::Text(BOUNDS.to_owned()));
    fields.set(OPENING, FieldValue::Json(json!({"uid": source.0, "reverts": source.1, "historyRestores": source.2, "ids": ids})));
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let dialog = HostedParamDialog::new(&ctx, KEY, fields, |fields| {
        ParamDialog::new(KEY, tl!("Placement Options"), params())
            .values(Bind::bound(fields))
            .footer_note(tl!("Applies now, and again when the linked file is relinked or updated."))
    })
    .held_ok();
    crate::dialogs::host::open_held(app, dialog, |app, result: &ParamResult| {
        let f = &result.fields;
        let Some(FieldValue::Json(opening)) = f.get(OPENING) else { return Err("the Placement Options target is missing".into()) };
        let Some(active) = app.session.active().filter(|document| Some(document.uid) == opening["uid"].as_u64()) else {
            return Err(tl!("Placement Options can only change the document where it was opened.").to_owned());
        };
        if Some(active.reverts) != opening["reverts"].as_u64() {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        if Some(active.history_restores) != opening["historyRestores"].as_u64() {
            return Err(tl!("Reopen Placement Options after Undo, Redo or a canceled edit.").to_owned());
        }
        // A mixed field is absent from the answer, and each image keeps its own value.
        let mut params = json!({ "ids": opening["ids"] });
        let preserve = f.text("preserve");
        if let Some(preserve) = preserve {
            params["preserve"] = json!(preserve);
        }
        // Bounds has nothing to align or clip: with it, each image keeps the alignment and the clip it has.
        if preserve != Some(BOUNDS) {
            if f.contains("align") {
                let align = f.int("align").and_then(|i| usize::try_from(i).ok()).and_then(|i| ALIGN.get(i));
                params["align"] = json!(align.ok_or_else(|| tl!("Pick an alignment point.").to_owned())?);
            }
            if let Some(clip) = f.bool("clip") {
                params["clip"] = json!(clip);
            }
        }
        // With nothing picked there is nothing to change, and no command to record.
        if params.as_object().is_none_or(|p| p.len() == 1) {
            return Ok(());
        }
        app.run(CMD, params).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use craft::ui::dialog::{HeldOk, dialog_id};
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
    use vectorcraft_engine::Session;

    use super::*;

    #[test]
    fn held_placement_options_keep_the_link_and_undo_in_the_opening_document() {
        let dir = vectorcraft_testkit::TempDir::new("placement-options-document");
        let path = dir.join("linked.png");
        let image = Image::from_raw(2, 2, ChannelLayout::Rgba, SampleType::U8, vec![255; 16]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        let link = |app: &mut VectorcraftApp| {
            app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
            app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap()
        };
        let source_link = link(&mut app);
        let other_link = link(&mut app);
        assert_eq!(source_link, other_link, "different documents reuse this object ID");
        let settings = |app: &mut VectorcraftApp| {
            let placement = app.run(CMD, json!({"ids": [source_link]})).unwrap()["placement"].clone();
            (placement, app.session.active().unwrap().history.undo.len())
        };
        let other = settings(&mut app);

        app.run("document.activate", json!({"index": 0})).unwrap();
        let starting = settings(&mut app);
        app.run("ui.placementOptionsDialog", json!({"ids": [source_link]})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(KEY);
        dialogs.with(|host| {
            host.set_json_field(&ctx, id, "preserve", json!("fit")).unwrap();
            assert!(!host.confirm_by_id(&ctx, id));
            assert_eq!(host.held_state(id), Some(HeldOk::Waiting));
        });

        app.run("document.activate", json!({"index": 1})).unwrap();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(settings(&mut app), other, "the other link and its undo history are preserved");
        assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));

        app.run("document.activate", json!({"index": 0})).unwrap();
        assert_eq!(settings(&mut app), starting);
        assert!(crate::dialogs::tests::confirm(&mut app));
        let (placement, steps) = settings(&mut app);
        assert_eq!(placement["preserve"], json!("fit"));
        assert_eq!(steps, starting.1 + 1);
    }

    #[test]
    fn held_placement_options_do_not_edit_a_link_restored_by_file_revert() {
        let dir = vectorcraft_testkit::TempDir::new("placement-options-revert");
        let path = dir.join("linked.png");
        let image = Image::from_raw(2, 2, ChannelLayout::Rgba, SampleType::U8, vec![255; 16]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let link = app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        let placement = |app: &mut VectorcraftApp| app.run(CMD, json!({"ids": [link]})).unwrap()["placement"].clone();
        let original = placement(&mut app);
        app.run(CMD, json!({"ids": [link], "preserve": "fill"})).unwrap();
        open(&mut app, &json!({"ids": [link]})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let dialog = dialog_id(KEY);
        let host = app.dialogs().unwrap();
        host.with(|h| {
            h.set_json_field(&ctx, dialog, "preserve", json!("fit")).unwrap();
            assert!(!h.confirm_by_id(&ctx, dialog));
        });
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(placement(&mut app), original);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(host.with(|h| h.held_state(dialog)), Some(HeldOk::Refused(_))));

        host.with(|h| h.cancel_by_id(&ctx, dialog));
        open(&mut app, &json!({"ids": [link]})).unwrap();
        crate::tests::picks::answer_dialog(&mut app, dialog, &[("preserve", json!("fit"))], true);
        assert_eq!(placement(&mut app)["preserve"], "fit");
    }

    #[test]
    fn held_placement_options_do_not_edit_an_image_placed_after_undo() {
        let dir = vectorcraft_testkit::TempDir::new("placement-options-undo");
        let path = dir.join("linked.png");
        let image = Image::from_raw(2, 2, ChannelLayout::Rgba, SampleType::U8, vec![255; 16]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let place = |app: &mut VectorcraftApp| {
            app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap()
        };
        let link = place(&mut app);
        let placement = |app: &mut VectorcraftApp| app.run(CMD, json!({"ids": [link]})).unwrap()["placement"].clone();
        open(&mut app, &json!({"ids": [link]})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let dialog = dialog_id(KEY);
        let host = app.dialogs().unwrap();
        host.with(|h| {
            h.set_json_field(&ctx, dialog, "preserve", json!("fit")).unwrap();
            assert!(!h.confirm_by_id(&ctx, dialog));
        });
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(place(&mut app), link, "the replacement image takes the undone image's id");
        let original = placement(&mut app);
        let undo = app.session.active().unwrap().history.undo.len();
        crate::dialogs::host::pump(&mut app, &ctx);
        assert_eq!(placement(&mut app), original, "the replacement image keeps its Placement Options");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(matches!(host.with(|h| h.held_state(dialog)), Some(HeldOk::Refused(_))));
    }

    /// The Placement Options requests in docs/control-protocol.md that the test sends.
    const CONTROL_PLACEMENT: [&str; 3] = [
        "`ui.placementOptionsDialog {ids?}` for agents",
        "`align`: an index from 0 to 8, row by row from the top left, so 0 is the top left, 4 the center and 8 the bottom right",
        "`align` and `clip` take input only while `preserve` is not `bounds`",
    ];

    /// Placement Options answered with the requests docs/control-protocol.md gives, sent through the control channel:
    /// the dialog lists no `ids`, `align` takes no input while `preserve` is `bounds`, and `align` 8 is the bottom
    /// right.
    #[test]
    fn the_documented_placement_options_requests_set_the_alignment() {
        crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_PLACEMENT);
        let dir = vectorcraft_testkit::TempDir::new("placement-options-documented");
        let path = dir.join("linked.png");
        let image = Image::from_raw(2, 2, ChannelLayout::Rgba, SampleType::U8, vec![255; 16]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let link = app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
        app.run("ui.placementOptionsDialog", json!({"ids": [link]})).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the dialog is listed");
        assert_eq!(listed["key"], KEY, "{listed}");
        assert!(listed["fields"].get("ids").is_none(), "Placement Options lists no `ids`: {listed}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "ids", "value": [link]}));
        assert_eq!(r["error"], "unknown field `ids`", "{r}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "preserve", "value": "bounds"}));
        assert_eq!(r["ok"], true, "{r}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "align", "value": 8}));
        assert_eq!(r["ok"], false, "`align` takes no input with Bounds: {r}");
        for (method, params) in [
            ("ui.dialog.set", json!({"field": "preserve", "value": "fit"})),
            ("ui.dialog.set", json!({"field": "align", "value": 8})),
            ("ui.dialog.set", json!({"field": "clip", "value": true})),
            ("ui.dialog.confirm", json!({})),
        ] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
        }
        let placement = app.run(CMD, json!({"ids": [link]})).unwrap()["placement"].clone();
        assert_eq!(placement, json!({"preserve": "fit", "align": "bottomRight", "clip": true}), "`align` 8 is the bottom right");
    }

    /// OK refuses an `align` that is not an index from 0 to 8 instead of applying the center, and the dialog stays
    /// open. With Bounds, which has nothing to align, OK leaves such an `align` out and keeps the alignment.
    #[test]
    fn placement_options_refuse_an_alignment_that_is_not_an_index() {
        let dir = vectorcraft_testkit::TempDir::new("placement-options-align");
        let path = dir.join("linked.png");
        let image = Image::from_raw(2, 2, ChannelLayout::Rgba, SampleType::U8, vec![255; 16]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let link = app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
        let placement = |app: &mut VectorcraftApp| app.run(CMD, json!({"ids": [link]})).unwrap()["placement"].clone();
        app.run(CMD, json!({"ids": [link], "align": "bottomRight"})).unwrap();
        let original = placement(&mut app);
        let undo = app.session.active().unwrap().history.undo.len();
        app.run("ui.placementOptionsDialog", json!({"ids": [link]})).unwrap();
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "preserve", "value": "fit"}));
        assert_eq!(r["ok"], true, "{r}");
        for value in [json!("topLeft"), json!(9), json!(-1)] {
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "align", "value": value}));
            assert_eq!(r["ok"], true, "{r}");
            let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
            assert_eq!(r["ok"], false, "OK takes `align` {value}: {r}");
            assert_eq!(placement(&mut app), original, "`align` {value} changes nothing");
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "`align` {value} records no undo step");
        }
        for (method, params) in [("ui.dialog.set", json!({"field": "preserve", "value": "bounds"})), ("ui.dialog.confirm", json!({}))] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
        }
        let want = json!({"preserve": "bounds", "align": original["align"], "clip": false});
        assert_eq!(placement(&mut app), want, "Bounds keeps the alignment it had");
    }

    /// An `align` that is not an index shows no point picked, and clicking a point replaces it, so OK applies that point.
    #[test]
    fn a_picked_point_replaces_an_alignment_that_is_not_an_index() {
        use craft::ui::testing::{Fixture, Room};
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = vectorcraft_testkit::TempDir::new("placement-options-align-pick");
        let path = dir.join("linked.png");
        let image = Image::from_raw(2, 2, ChannelLayout::Rgba, SampleType::U8, vec![255; 16]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let link = app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| crate::tests::picks::dialogs(&mut shown.borrow_mut(), ui));
        fixture.in_room(Room::Window);
        {
            let mut app = app.borrow_mut();
            app.ui_ctx = Some(fixture.ctx().clone());
            app.run("ui.placementOptionsDialog", json!({"ids": [link]})).unwrap();
            for (field, value) in [("preserve", json!("fit")), ("align", json!("topLeft"))] {
                let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
                assert_eq!(r["ok"], true, "{r}");
            }
        }
        fixture.settle();
        let point = fixture.by_label("Top left").expect("the top left point");
        fixture.click(&point).settle();
        let mut app = app.borrow_mut();
        let r = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
        assert_eq!(r["ok"], true, "OK takes the picked point: {r}");
        let placement = app.run(CMD, json!({"ids": [link]})).unwrap()["placement"].clone();
        assert_eq!(placement["align"], "topLeft", "{placement}");
    }

    #[test]
    fn seeded_placement_dialogs_only_commit_on_ok() {
        let dir = vectorcraft_testkit::TempDir::new("placement-history");
        let paths = ["wide.png", "tall.png"].map(|name| dir.join(name));
        for (path, (w, h)) in paths.iter().zip([(6, 2), (2, 6)]) {
            let image = Image::from_raw(w, h, ChannelLayout::Rgba, SampleType::U8, vec![255; 48]).unwrap();
            std::fs::write(path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        }
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        for seed in 0..4 {
            app.run("file.new", json!({"width":400,"height":300})).unwrap();
            let ids = [true, false]
                .map(|link| app.run("file.place", json!({"path":paths[0],"at":[100,100],"link":link})).unwrap()["ids"][0].as_u64().unwrap());
            let snapshot = |app: &VectorcraftApp| app.session.active().unwrap().doc.clone();
            let depth = app.session.active().unwrap().history.undo.len();
            let mut state = [(Some(0), "bounds", false), (None, "bounds", false)];
            let (mut undo, mut redo) = (vec![], vec![]);
            let mut rng = vectorcraft_color::recolor::Rng::new(seed);
            for step in 0..24 {
                let n = rng.next_u64() as usize;
                let i = n % 2;
                let id = ids[i];
                let before = (state, snapshot(&app));
                let op = n / 2 % 6;
                match op {
                    0 | 1 if (op == 0 && !undo.is_empty()) || (op == 1 && !redo.is_empty()) => {
                        let (from, to, cmd) = if op == 0 { (&mut undo, &mut redo, "edit.undo") } else { (&mut redo, &mut undo, "edit.redo") };
                        app.run(cmd, json!({})).unwrap();
                        let (old, doc) = from.pop().unwrap();
                        assert!(snapshot(&app) == doc, "{seed}/{step} {cmd}");
                        state = old;
                        to.push(before);
                    }
                    2 => {
                        let file = usize::from(state[i].0 == Some(0));
                        app.run("links.relink", json!({"ids":[id],"path":paths[file]})).unwrap();
                        state[i].0 = Some(file);
                        undo.push(before);
                        redo.clear();
                    }
                    _ => {
                        open(&mut app, &json!({"ids":[id]})).unwrap();
                        let set = |app: &mut VectorcraftApp, field: &str, value: Value| {
                            let r = crate::testing::control_reply(app, "ui.dialog.set", json!({"field":field,"value":value}));
                            assert_eq!(r["ok"], true, "{r}");
                        };
                        let mode = ["fit", "fill", "fileDimensions", "transforms"][n / 12 % 4];
                        let clip = !state[i].2;
                        set(&mut app, "preserve", json!(mode));
                        set(&mut app, "clip", json!(clip));
                        assert!(snapshot(&app) == before.1);
                        if op == 3 {
                            let r = crate::testing::control_reply(&mut app, "ui.dialog.cancel", json!({}));
                            assert_eq!(r["ok"], true, "{r}");
                            assert!(snapshot(&app) == before.1);
                        } else {
                            assert!(crate::dialogs::tests::confirm(&mut app));
                            state[i] = (state[i].0, mode, clip);
                            undo.push(before);
                            redo.clear();
                        }
                    }
                }
                let active = app.session.active().unwrap();
                assert_eq!((active.history.undo.len(), active.history.redo.len()), (depth + undo.len(), redo.len()), "{seed}/{step}");
                for (id, (file, mode, clip)) in ids.into_iter().zip(state) {
                    let node = active.doc.node(vectorcraft_doc::NodeId(id)).unwrap();
                    let vectorcraft_doc::NodeKind::Image(im) = &node.kind else { panic!("lost image {id} at {seed}/{step}") };
                    assert_eq!(im.link.as_ref().map(|l| std::path::Path::new(&l.path)), file.map(|j| paths[j].as_path()));
                    assert_eq!((im.placement.preserve.id(), im.placement.clip), (mode, clip), "{seed}/{step}");
                }
            }
            assert!(app.session.close_document(0));
        }
    }

    /// OK says in the status bar when File Dimensions waits for a file, and that an embedded image, or one in a symbol,
    /// only keeps the options for now.
    #[test]
    fn ok_says_what_waits_for_a_file() {
        let dir = vectorcraft_testkit::TempDir::new("placement-waits");
        let path = dir.join("photo.png");
        let image = Image::from_raw(600, 300, ChannelLayout::Rgba, SampleType::U8, vec![255; 720_000]).unwrap();
        std::fs::write(&path, craft_image_codecs::encode(&image, Format::Png, &EncodeOptions::default()).unwrap()).unwrap();
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        // The linked one last: its file goes.
        for link in [false, true] {
            app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
            let id = app.run("file.place", json!({"path": path, "at": [400, 300], "link": link})).unwrap()["ids"][0].clone();
            if link {
                let saved = dir.join("card.vectorcraft");
                app.run("document.save", json!({"path": saved})).unwrap();
                std::fs::remove_file(&path).unwrap();
                app.run("document.open", json!({"path": saved})).unwrap();
            }
            open(&mut app, &json!({"ids": [id]})).unwrap();
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "preserve", "value": "fileDimensions"}));
            assert_eq!(r["ok"], true, "{r}");
            assert!(crate::dialogs::tests::confirm(&mut app));
            let want = if link { "File Dimensions needs the linked file" } else { "Embedded images only keep their Placement Options" };
            let shown = app.status_parts();
            assert!(shown.iter().any(|part| part.contains(want)), "link {link}: {shown:?}");
        }
        // One in a symbol waits for a relink.
        app.run("select.all", json!({})).unwrap();
        app.run("symbol.new", json!({"name": "Waits"})).unwrap();
        let mut inner = None;
        app.session.active().unwrap().doc.symbols[0].art.walk(&mut |n: &vectorcraft_doc::Node| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
                inner = Some(n.id.0);
            }
        });
        open(&mut app, &json!({"ids": [inner.unwrap()]})).unwrap();
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "preserve", "value": "fill"}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(crate::dialogs::tests::confirm(&mut app));
        let shown = app.status_parts();
        assert!(shown.iter().any(|part| part.contains("Linked files in symbols")), "{shown:?}");
    }
}
