//! Output Settings (Save for Web's Output Settings… button): how the HTML page is written, the names and the folder of
//! the files beside it, and the page's background. OK runs `webExport.settings` with the changed `outputSettings`, which
//! Save for Web's exports then use; Cancel leaves them as they were.
//!
//! Fields: the keys of `outputSettings` of `document.exportForWeb`.

use craft::host::PickRequest;
use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogId, HeldOk, dialog_id};
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamTab};
use craft::ui::runtime::requests::PathKind;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::webexport::{BACKGROUND_TYPES, background_hidden};

use crate::dialogs::png_options::{check, choice, color_choice, set_color_choice};
use crate::dialogs::row_color::ColorForm;
use crate::dialogs::{form, host};
use crate::{VectorcraftApp, file_asks, io};

/// The dialog kind of Output Settings.
pub(crate) const KIND: &str = "webOutputSettings";
/// The Background Color values and their labels, then `Other` (a color).
const BACKGROUNDS: [&str; 4] = ["none", "matte", "white", "black"];
const BACKGROUND_LABELS: [&str; 5] = ["None", "Matte", "White", "Black", "Other"];

/// Open the dialog over Save for Web (`parent`) with the remembered output settings.
pub(super) fn open(app: &mut VectorcraftApp, parent: DialogId) {
    let Some(ctx) = app.ui_ctx.clone() else { return };
    let web = io::is_web(app);
    let tabs = tabs(web);
    let rows: Vec<Param> = tabs.iter().flat_map(|tab| tab.params.iter().cloned()).collect();
    let settings = json!(app.session.last_web_settings().output_settings);
    let fields = settings.as_object().map(|m| form::fields_of(&rows, m)).unwrap_or_default();
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Output Settings"), Vec::<Param>::new()).tabs(tabs.clone()).collection_body(false).values(Bind::bound(fields))
    });
    host::open_held_with(
        app,
        dialog,
        move |app, answer| {
            // An automation confirm is answered at a later pass, within the request's scope.
            let scope = app.web_export.output_scope.take();
            let mut settings = form::json_of(&rows, &answer.fields);
            if web {
                // The page refers to an image given by path: there is no file to copy.
                settings.insert("copyBackground".into(), json!(false));
            }
            // A background that is still the remembered one is not given again: the request may not see it.
            if settings.get("backgroundImage") == json!(app.session.last_web_settings().output_settings).get("backgroundImage") {
                settings.remove("backgroundImage");
            }
            let mut keep = || app.run("webExport.settings", json!({ "outputSettings": settings })).map(|_: Value| ());
            match scope {
                Some(scope) => scope.run(keep),
                None => keep(),
            }
        },
        host::HeldOptions { parent: Some(parent), cancel: None },
    );
}

/// The dialog's tabs. The web build (`web`) reads no files, so it has no background file to browse for or copy.
fn tabs(web: bool) -> Vec<ParamTab> {
    let case = |key, label| choice(key, label, &["lower", "upper"], &["Lowercase", "Uppercase"]).enabled_when("xhtml", false);
    let text = |key, label: &'static str| Param::new(key, tl!(label), ParamKind::text(""));
    let mut image = text("backgroundImage", "Image:").hint(tl!("None")).enabled_when("pageView", "image");
    if !web {
        image = image.browse(PathKind::open_file(&BACKGROUND_TYPES));
    }
    vec![
        ParamTab::new(
            tl!("HTML"),
            vec![
                check("xhtml", "Output XHTML", false),
                case("tagCase", "Tags:"),
                case("attributeCase", "Attributes:"),
                choice("indent", "Indent:", &["none", "tab", "spaces2", "spaces4", "spaces8"], &["None", "Tabs", "2 Spaces", "4 Spaces", "8 Spaces"]),
                choice("lineEndings", "Line Endings:", &["lf", "crlf", "cr"], &["Unix (LF)", "Windows (CR/LF)", "Classic Mac OS (CR)"]),
                choice("encoding", "Encoding:", &["utf8", "latin1"], &["Unicode (UTF-8)", "Western (ISO 8859-1)"]),
                check("comments", "Include Comments", false),
                check("alwaysAlt", "Always Add Alt Attribute", true).enabled_when("xhtml", false),
                check("alwaysQuote", "Always Quote Attributes", true).enabled_when("xhtml", false),
                check("zeroMargins", "Zero Margins on Body Tag", true),
            ],
        )
        .key("html"),
        ParamTab::new(
            tl!("Slices"),
            vec![
                choice("positions", "Position Slices:", &["inline", "id", "class"], &["Inline Styles", "By ID", "By Class"]),
                text("sliceName", "Default Slice Names:").hint("<document>_##"),
            ],
        )
        .key("slices"),
        ParamTab::new(
            tl!("Background"),
            vec![
                choice("pageView", "View Document As:", &["image", "background"], &["Image", "Background"]),
                image,
                check("copyBackground", "Copy Background Image When Saving", true).enabled_when("pageView", "image").shown(!web),
                color_choice(
                    "backgroundColor",
                    "Color:",
                    &BACKGROUNDS,
                    &BACKGROUND_LABELS,
                    |_| 0,
                    // The setting is text.
                    ColorForm::WorkingText,
                    |fields, key, value| set_color_choice(fields, key, &value, &BACKGROUNDS, ColorForm::WorkingText),
                ),
            ],
        )
        .key("background"),
        ParamTab::new(
            tl!("Saving Files"),
            vec![
                text("fileName", "Image File Names:").hint("<name>"),
                text("imagesFolder", "Images Folder:").hint(tl!("Beside the Page")),
                Param::read_only_text("__names", "", tl!("Names can use <document>, <name>, <index>, ####, <format> and YYYYMMDD.")).full_width(),
            ],
        )
        .key("files"),
    ]
}

/// Empties the background image of an open Output Settings in the list of open `dialogs` a reply shows (`ui.inspect`,
/// `ui.dialog.set`, `ui.dialogReset`) when the request may not see it ([`background_hidden`]).
pub(crate) fn show_background(dialogs: &mut Value) {
    for dialog in dialogs.as_array_mut().into_iter().flatten().filter(|d| d["key"] == KIND) {
        if let Some(Value::String(image)) = dialog.pointer_mut("/fields/backgroundImage")
            && background_hidden(image)
        {
            image.clear();
        }
    }
}

/// Answers the background image row's Browse, and forgets the scope of an automation confirm that filed no OK.
pub(super) fn pump(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KIND);
    if dialogs.with(|h| h.held_state(id)) != Some(HeldOk::Waiting) {
        app.web_export.output_scope = None;
    }
    let Some(request) = dialogs.with(|h| h.get_mut_by_id::<HostedParamDialog>(id).and_then(HostedParamDialog::pick_path)) else { return };
    let pick = PickRequest::open("webBackground").filter(tl!("Images"), &BACKGROUND_TYPES);
    file_asks::browse(app, id, request, pick, file_asks::answer_path);
}
