//! File › Print Label…: prints an artboard or the selection on a label printer that the system does
//! not list, over the network or a serial port, and shows the dots that will print as the fields
//! change.
//!
//! Fields: on the desktop, `printer` (`new`, or a printer used before, as `network:<address>` or
//! `serial:<port>`), `connection` (`network` | `serial`), `address` (`host` or `host:port`; port
//! 9100 by default), `serialPort`, `baud` and `flow` (`software` | `hardware` | `none`); everywhere
//! the keys of `labelPrint.preview`: `language` (`tspl` | `zpl` | `escpos`), `dpi`, `darkness`
//! (unset: as the printer is set; hidden where the language sets none), `width` and `length` (mm;
//! length unset: as long as the picture), `stock` (`printer` | `gap` | `continuous`), `gap` (mm),
//! `copies`, `artboard` (`active` or an index), `size` (`fit` | `actual`), `turn` (`0` | `90` |
//! `180` | `270`), `dither` (`diffusion` | `pattern` | `none`) and `threshold` (with `none`); and
//! `source` (`artboard` | `selection`). The `preview` row draws the label's dots, which [`pump`]
//! makes again whenever the fields, the selection or the document change, and shows the commands of
//! the last Dry Run and the progress or result of a send.
//!
//! Dry Run (`ui.labelPrintDryRun`) describes the job of the shown label as `labelPrint.dryRun` does.
//! Print Label sends the same job to the printer in the background, and is Cancel while it can be canceled. Only the person at the
//! keyboard starts a send. Done keeps the settings and closes. Print Label and Dry Run keep them
//! too, and Print Label remembers the printer with the settings of its connection, language and
//! label: choosing it in Printer loads them. Closing the dialog cancels a send that runs.

use std::sync::{Arc, Mutex, PoisonError, mpsc};

use craft::theme::variant::Tone;
use craft::ui::contract::{Bind, Politeness, Props as _, Scroll, Show as _, ShowContainer as _, announce};
use craft::ui::dialog::dialog_id;
use craft::ui::display::{Picture, PictureSize, Progress, Text};
use craft::ui::layout_components::Stack;
use craft::ui::list::ThumbSize;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::primitives::textures::Revision;
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::SelectableText;
use egui::{Color32, ColorImage};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::labelprint;
use vectorcraft_engine::cmd::toast::{Level, Toast};
use vectorcraft_label_print::send::{Control, SendError, Sent, Stage};
use vectorcraft_label_print::{Bitmap, Job, Language};
use vectorcraft_ui_dialogs::drawing_options::choice_param;

use super::cut::{Made, preview_key};
use super::form;
use super::host::open_held;
use crate::VectorcraftApp;

/// The dialog id.
pub const KIND: &str = "labelPrint";

/// The Dry Run button's action.
const DRY_RUN: &str = "dryRun";
/// The Print Label button's action, which sends the label or cancels a send.
const SEND: &str = "send";
/// `__sending`: the running send's stage and progress (JSON).
const SENDING: &str = "__sending";
/// `__sent`: how the last send ended (JSON).
const SENT: &str = "__sent";
/// `__preview`: the numbers of the label shown (JSON).
const PREVIEW: &str = "__preview";
/// `__error`: why the settings are refused.
const ERROR: &str = "__error";
/// `__transcript`: the first commands of the last Dry Run, their number and the job's bytes (JSON).
const TRANSCRIPT: &str = "__transcript";
/// The `printer` of a connection that is typed in.
const NEW: &str = "new";
/// The serial speed until another is set.
const DEFAULT_BAUD: i64 = 115_200;
/// The `artboard` of the active artboard.
const ACTIVE: &str = "active";
/// The printers remembered, the one used last first.
const MAX_PRINTERS: usize = 12;
/// The commands of a Dry Run that the dialog shows.
const SHOWN_LINES: usize = 200;
/// The longest side of the preview picture, in pixels; a longer label is drawn smaller.
const MAX_PREVIEW_SIDE: u32 = 2048;
/// How often a running send's progress is drawn.
const SEND_REDRAW: std::time::Duration = std::time::Duration::from_millis(100);
/// Why a press of Print Label that automation sent starts nothing.
const SEND_BY_PERSON: &str = "Only the person at the keyboard can send a label to a printer";
/// Why a press of Stop Waiting that automation sent leaves the send running.
const STOP_BY_PERSON: &str = "Only the person at the keyboard can stop waiting for the printer";
/// How long the message shows that the send of a dialog that has closed failed, in seconds.
const FAILED_SECONDS: f64 = 30.0;
/// The error of a send whose thread ended without a result.
const STOPPED: &str = "sending stopped";
/// The warning after a send that failed or was canceled once it had begun to write.
const PART_RECEIVED: &str = tl_later!("The printer may have received part of the label.");
/// Why Done is refused while a send runs.
const DONE_WHILE_SENDING: &str = "a label is being sent: wait for it to end, cancel it or stop waiting before closing Print Label";

/// The fields remembered with a printer.
const PRINTER_KEYS: [&str; 12] =
    ["connection", "address", "serialPort", "baud", "flow", "language", "dpi", "darkness", "width", "length", "stock", "gap"];
/// The fields that say where a label is sent. Automation does not change what is remembered of them.
const DESTINATION_KEYS: [&str; 5] = ["connection", "address", "serialPort", "baud", "flow"];

/// What the rows show beside their fields.
#[derive(Default)]
struct Shown {
    /// The dots that will print, with the number of the picture.
    picture: Option<(u64, Arc<ColorImage>)>,
    /// The ids and names of the remembered printers.
    printers: Vec<(String, String)>,
    /// The names of the document's artboards.
    artboards: Vec<String>,
    /// The first serial port found when the dialog opened.
    serial: Option<String>,
}

/// Print Label's part of the app.
#[derive(Default)]
pub(crate) struct State {
    open: Option<Open>,
    /// The send of a dialog that has closed, until it has let go of the printer.
    closing: Option<Sending>,
    /// The preview pictures drawn since the app started. A picture's number is its revision, so that
    /// no two are taken for one, also when the dialog has opened again.
    pictures: u64,
}

/// The open dialog.
struct Open {
    shown: Arc<Mutex<Shown>>,
    /// What the shown label was made from.
    made: Option<Made>,
    /// The shown label, which Dry Run describes and Print Label sends.
    label: Option<labelprint::Made>,
    /// Why the label of `made` is refused.
    error: Option<String>,
    /// Why the last Dry Run was refused, and what it was made from.
    refused: Option<(String, Option<Made>)>,
    /// What the shown Dry Run was made from.
    transcript: Option<Made>,
    /// The `printer` whose settings the fields hold.
    printer: String,
    sending: Option<Sending>,
}

/// A send running in the background.
struct Sending {
    control: Arc<Control>,
    /// The address or the serial port it sends to.
    to: String,
    /// What was sent, or why the send stopped, once it ends.
    done: mpsc::Receiver<Result<Sent, String>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Sending {
    /// Cancels before commit and limits the wait for a network printer once the dialog is gone.
    fn drop(&mut self) {
        self.control.cancel();
        self.control.set_window_closed(true);
    }
}

/// Whether Print Label is open.
pub(crate) fn is_open(app: &VectorcraftApp) -> bool {
    app.label_print.open.is_some() && fields_of(app).is_some()
}

/// The open dialog's fields.
fn fields_of(app: &VectorcraftApp) -> Option<DialogFields> {
    app.dialogs()?.with(|h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.fields().clone()))
}

/// Sets (or, for `None`, clears) the open dialog's `key`.
fn set_field(app: &VectorcraftApp, key: &str, value: Option<FieldValue>) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|h| {
        if let Some(d) = h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)) {
            match value {
                Some(v) => d.set_field(key, v),
                None => d.clear_field(key),
            }
        }
    });
}

fn language(fields: &DialogFields) -> Language {
    fields.text("language").and_then(Language::from_id).unwrap_or_default()
}

/// The id a printer is remembered by: its connection and where that leads.
fn printer_id(fields: &DialogFields) -> Option<String> {
    let serial = fields.text("connection") == Some("serial");
    let (kind, key) = if serial { ("serial", "serialPort") } else { ("network", "address") };
    fields.text(key).map(str::trim).filter(|t| !t.is_empty()).map(|t| format!("{kind}:{t}"))
}

/// The remembered printers: their settings, the one used last first.
fn remembered(app: &VectorcraftApp) -> Vec<Map<String, Value>> {
    app.ui.label_print["printers"].as_array().into_iter().flatten().filter_map(|p| p.as_object().cloned()).collect()
}

/// The ids and names of the remembered printers.
fn printer_names(app: &VectorcraftApp) -> Vec<(String, String)> {
    let named = |p: Map<String, Value>| {
        let id = p.get("id")?.as_str()?.to_string();
        let (_, name) = id.split_once(':')?;
        Some((id.clone(), name.to_string()))
    };
    remembered(app).into_iter().filter_map(named).collect()
}

/// The names of the active document's artboards.
fn artboard_names(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().map(|st| st.doc.artboards.iter().map(|a| a.name.clone()).collect()).unwrap_or_default()
}

/// The row that chooses which of the artboards `names` prints.
fn artboard_row(names: &[String]) -> Param {
    let mut rows = vec![(ACTIVE.to_string(), Label::from(tl!("Active Artboard").to_string()))];
    rows.extend(names.iter().enumerate().map(|(i, name)| (i.to_string(), Label::from(format!("{}: {name}", i + 1)))));
    Param::new("artboard", tl!("Artboard:"), ParamKind::choice(rows, Some(ACTIVE.to_string())))
}

/// A number row that a check box switches on: unset, the key is left out.
fn optional(key: &str, label: &'static str, (min, max): (f64, f64), initial: f64, decimals: u32) -> Param {
    Param::new(key, label, ParamKind::optional_number(min, max, None, initial, decimals))
}

/// A number row from `min` to `max`.
fn number(key: &str, label: &'static str, default: f64, (min, max): (f64, f64), decimals: u32) -> Param {
    Param::number(key, label, default, 1.0, decimals).bounds(Some(min), Some(max))
}

/// The rows, for the language and connection `fields` choose.
fn rows(shown: &Arc<Mutex<Shown>>, fields: &DialogFields) -> Vec<Param> {
    let language = language(fields);
    let darkness = language.darkness().map(|r| (f64::from(*r.start()), f64::from(*r.end())));
    let stock = fields.text("stock").unwrap_or_default();
    let artboard = artboard_row(&shown.lock().unwrap_or_else(PoisonError::into_inner).artboards);
    let mut rows = connection_rows(shown, fields);
    rows.extend([
        choice_param("language", tl!("Language:"), Language::ALL.map(|l| (l.id(), l.name()))),
        number("dpi", tl!("Resolution (dpi):"), 203.0, (100.0, 1200.0), 1),
        optional("darkness", tl!("Darkness:"), darkness.unwrap_or((0.0, 30.0)), 8.0, 0).shown(darkness.is_some()),
        Param::section(tl!("Label")),
        number("width", tl!("Width (mm):"), 50.0, (3.0, 2000.0), 1)
            .tooltip(tl!("The width the printer prints, which on a receipt printer is less than the paper's: 48 mm on a 58 mm roll.")),
        optional("length", tl!("Length (mm):"), (3.0, 2000.0), 30.0, 1).tooltip(tl!(
            "Without a length, the label is as long as the picture. Enter the real length for separate labels. A ZPL printer may keep the length it measured itself, so the preview can show art below the real label."
        )),
        choice_param(
            "stock",
            tl!("Labels:"),
            [("printer", tl_later!("As the Printer Is Set")), ("gap", tl_later!("Separate, with a Gap")), ("continuous", tl_later!("Continuous"))],
        )
        .shown(language.sets_stock()),
        number("gap", tl!("Gap (mm):"), 2.0, (0.5, 25.0), 1).shown(language == Language::Tspl && stock == "gap"),
        Param::new("copies", tl!("Copies:"), ParamKind::int(Some(1), Some(1000), 1)),
        Param::section(tl!("Picture")),
        choice_param("source", tl!("Print:"), [("artboard", tl_later!("Artboard")), ("selection", tl_later!("Selection"))]),
        artboard.shown(fields.text("source") != Some("selection")),
        choice_param("size", tl!("Size:"), [("fit", tl_later!("Fit to Label")), ("actual", tl_later!("Actual Size"))]),
        choice_param("turn", tl!("Rotation:"), [("0", "0°"), ("90", "90°"), ("180", "180°"), ("270", "270°")]),
        choice_param(
            "dither",
            tl!("Dither:"),
            [("diffusion", tl_later!("Diffusion")), ("pattern", tl_later!("Pattern")), ("none", tl_later!("None"))],
        ),
        Param::new("threshold", tl!("Threshold:"), ParamKind::int(Some(1), Some(255), 128)).shown(fields.text("dither") == Some("none")),
    ]);
    let preview = Arc::clone(shown);
    rows.push(
        Param::custom("preview", tl!("Preview:"), move |ui, fields, _| preview_ui(ui, fields, &preview))
            .companions([PREVIEW, ERROR, TRANSCRIPT, SENDING, SENT])
            .on_set(|_, key, _| Err(format!("`{key}` is what the dialog shows and cannot be set")))
            .full_width(),
    );
    rows
}

/// The rows that say which printer Send sends to, each shown for its kind of connection. The web
/// build sends nothing, so it has none.
fn connection_rows(shown: &Arc<Mutex<Shown>>, fields: &DialogFields) -> Vec<Param> {
    if cfg!(target_arch = "wasm32") {
        return Vec::new();
    }
    let shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
    let mut printers = vec![(NEW.to_string(), Label::from(tl!("New Printer").to_string()))];
    printers.extend(shown.printers.iter().map(|(id, name)| (id.clone(), Label::from(name.clone()))));
    let serial = fields.text("connection") == Some("serial");
    vec![
        Param::new("printer", tl!("Printer:"), ParamKind::choice(printers, Some(NEW.to_string()))),
        choice_param("connection", tl!("Connection:"), [("network", tl_later!("Network")), ("serial", tl_later!("Serial Port"))]),
        Param::new("address", tl!("Address:"), ParamKind::text("")).shown(!serial),
        Param::new("serialPort", tl!("Serial Port:"), ParamKind::text(shown.serial.clone().unwrap_or_default())).shown(serial),
        Param::new("baud", tl!("Speed (bits per second):"), ParamKind::int(Some(1200), Some(921_600), DEFAULT_BAUD)).shown(serial),
        choice_param(
            "flow",
            tl!("Flow Control:"),
            [("software", tl_later!("Software (XON/XOFF)")), ("hardware", tl_later!("Hardware (RTS/CTS)")), ("none", tl_later!("None"))],
        )
        .shown(serial),
    ]
}

/// The values of the fields that are always set.
fn defaults() -> Map<String, Value> {
    let values = json!({
        "printer": NEW, "connection": "network", "baud": DEFAULT_BAUD, "flow": "software", "language": Language::default().id(),
        "dpi": 203.0, "width": 50.0, "stock": "printer", "gap": 2.0, "copies": 1, "source": "artboard", "artboard": ACTIVE, "size": "fit",
        "turn": "0", "dither": "diffusion", "threshold": 128,
    });
    values.as_object().cloned().unwrap_or_default()
}

/// The params of `labelPrint.preview` and `labelPrint.dryRun` for `fields`: a setting that the
/// language or another field leaves no use for is left out.
fn params(fields: &DialogFields) -> Value {
    let language = language(fields);
    let text = |key: &str| fields.text(key).unwrap_or_default();
    // Fractions go out as entered, so that the command can say that it needs a whole number.
    let whole = |key: &str| fields.number(key).map(|n| if n.fract() == 0.0 { json!(n as i64) } else { json!(n) });
    let stock = Some(text("stock")).filter(|s| language.sets_stock() && matches!(*s, "gap" | "continuous"));
    let turn: f64 = text("turn").parse().unwrap_or(0.0);
    let selection = text("source") == "selection";
    let artboard: Option<usize> = text("artboard").parse().ok();
    let set = [
        ("language", Some(json!(language.id()))),
        ("dpi", fields.number("dpi").map(Value::from)),
        ("width", fields.number("width").map(Value::from)),
        ("length", fields.number("length").map(Value::from)),
        ("darkness", whole("darkness").filter(|_| language.darkness().is_some())),
        ("stock", stock.map(Value::from)),
        ("gap", fields.number("gap").filter(|_| language == Language::Tspl && stock == Some("gap")).map(Value::from)),
        ("copies", whole("copies")),
        ("selection", selection.then_some(json!(true))),
        ("artboard", artboard.filter(|_| !selection).map(Value::from)),
        ("size", fields.text("size").map(Value::from)),
        ("turn", Some(json!(turn))),
        ("dither", fields.text("dither").map(Value::from)),
        ("threshold", whole("threshold").filter(|_| text("dither") == "none")),
    ];
    Value::Object(set.into_iter().filter_map(|(key, value)| Some((key.to_string(), value?))).collect())
}

/// [`params`] with the index of the artboard that is active in the document's view when the active one
/// prints, so that the preview, Dry Run and Print Label take the same one.
fn label_params(app: &mut VectorcraftApp, fields: &DialogFields) -> Value {
    crate::io::remember_active_artboard(app);
    let mut p = params(fields);
    if p.get("selection").is_none()
        && p.get("artboard").is_none()
        && let Some(st) = app.session.active()
        && let Some(index) = st.doc.artboards.iter().position(|a| Some(a.id) == st.active_artboard)
    {
        p["artboard"] = json!(index);
    }
    p
}

/// Open Print Label.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document".into());
    }
    if is_open(app) {
        // Keeps the progress of a send that runs.
        if app.label_print.open.as_ref().is_some_and(|o| o.sending.is_some()) {
            return Ok(Value::Null);
        }
    } else if let Some(closed) = app.label_print.open.take() {
        close(app, closed);
    }
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let shown = Shown { picture: None, printers: printer_names(app), artboards: artboard_names(app), serial: first_serial_port() };
    let shown = Arc::new(Mutex::new(shown));
    let mut json = defaults();
    json.extend(app.ui.label_print["last"].as_object().cloned().unwrap_or_default());
    let probe = form::fields_of(&rows(&shown, &DialogFields::new()), &json);
    let mut fields = form::fields_of(&rows(&shown, &probe), &json);
    let used = printer_id(&fields).filter(|id| printer_names(app).iter().any(|(known, _)| known == id));
    let printer = used.unwrap_or_else(|| NEW.to_string());
    fields.set("printer", FieldValue::Text(printer.clone()));
    let rows_shown = Arc::clone(&shown);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        let send = send_button(fields);
        ParamDialog::new(KIND, tl!("Print Label"), rows(&rows_shown, fields))
            .values(Bind::bound(fields))
            .ok_label(tl!("Done").into())
            .extra_buttons(vec![(DRY_RUN.into(), FooterButton::new(tl!("Dry Run"), DialogRole::Other).stays_open(true)), (SEND.into(), send)])
    });
    if open_held(app, dialog, |app, result: &ParamResult| confirm(app, &result.fields)).is_none() {
        return Err("no window".into());
    }
    // A send whose dialog closed before is shown again, so that the person can stop its wait.
    let sending = app.label_print.closing.take();
    if let Some(sending) = &sending {
        sending.control.set_window_closed(false);
    }
    app.label_print.open = Some(Open { shown, made: None, label: None, error: None, refused: None, transcript: None, printer, sending });
    show_sending(app);
    Ok(Value::Null)
}

#[cfg(not(target_arch = "wasm32"))]
fn first_serial_port() -> Option<String> {
    vectorcraft_label_print::device::serial_ports().unwrap_or_default().into_iter().next()
}

#[cfg(target_arch = "wasm32")]
fn first_serial_port() -> Option<String> {
    None
}

/// Cancels the send of a dialog that has closed and says how far it got. A label whose commands that
/// print have gone out is not canceled: its connection stays until the printer has taken the end.
fn close(app: &mut VectorcraftApp, mut closed: Open) {
    let Some(sending) = closed.sending.take() else { return };
    sending.control.cancel();
    sending.control.set_window_closed(true);
    app.status(if sending.control.canceled() {
        tl_later!("Closing Print Label canceled the label that was being sent.").to_string()
    } else {
        crate::i18n::fmt(tl_later!("The label was sent to {printer}. The printer may still be taking the end."), &[("printer", &sending.to)])
    });
    app.label_print.closing = Some(sending);
    follow_closing(app);
}

/// Says how the send of a dialog that has closed ended, once it has, and when a part of a label that
/// was canceled or failed can have reached the printer. A cancel before that is not said again after
/// [`close`].
fn follow_closing(app: &mut VectorcraftApp) {
    let Some(sending) = app.label_print.closing.as_ref() else { return };
    let result = match sending.done.try_recv() {
        Ok(result) => result,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(mpsc::TryRecvError::Disconnected) => Err(STOPPED.to_string()),
    };
    let Some(sending) = app.label_print.closing.take() else { return };
    let message = match result {
        Ok(sent) => return app.status(filled_sent_text(sent_text(sent.confirmed), &sending.to, sent.bytes as u64)),
        Err(message) => message,
    };
    // The status bar can be hidden, and the printer may need the person before the next label.
    let mut say = |message: &str, level: Level| {
        let text = format!("{}: {message}", sending.to);
        app.session.toast(Toast { seconds: FAILED_SECONDS, ..Toast::own(text.clone(), level) });
        app.status(text);
    };
    if sending.control.started() {
        say(PART_RECEIVED, Level::Warning);
    }
    if message != SendError::Canceled.to_string() {
        say(&message, Level::Error);
    }
}

/// How a send ended, in English, which the printer has `confirmed` or not ([`Sent::confirmed`]).
fn sent_text(confirmed: bool) -> &'static str {
    if confirmed {
        tl_later!("Sent {bytes} bytes to {printer}.")
    } else {
        tl_later!("Sent {bytes} bytes to {printer}. The printer has not confirmed that it took all of them.")
    }
}

/// `text`, a [`sent_text`] in the language it is shown in, with its values.
fn filled_sent_text(text: &str, printer: &str, bytes: u64) -> String {
    crate::i18n::fmt(text, &[("bytes", &bytes.to_string()), ("printer", printer)])
}

/// The stage shown when the send button is drawn or pressed.
fn shown_stage(fields: &DialogFields) -> Option<&str> {
    match fields.get(SENDING) {
        Some(FieldValue::Json(s)) => s["stage"].as_str(),
        _ => None,
    }
}

/// Print Label. While a send runs it is Cancel Printing, and Stop Waiting once only the end is left.
fn send_button(fields: &DialogFields) -> FooterButton {
    if cfg!(target_arch = "wasm32") {
        return FooterButton::new(tl!("Print Label"), DialogRole::Other)
            .enabled(false)
            .disabled_reason(tl!("Printing labels needs the desktop app."))
            .stays_open(true);
    }
    let name = match shown_stage(fields) {
        Some("closing") => tl!("Stop Waiting"),
        Some(_) => tl!("Cancel Printing"),
        None => tl!("Print Label"),
    };
    FooterButton::new(name, DialogRole::Other).stays_open(true)
}

/// Keeps the settings of `fields` for the next time the dialog opens, and with `printer` the
/// printer they send to. Where labels are sent stays as it was remembered when automation acts, so
/// that a person's next label does not go to a printer that automation entered.
fn remember(app: &mut VectorcraftApp, fields: &DialogFields, printer: bool) {
    let mut last = form::json_of(&rows(&Arc::default(), fields), fields);
    // The artboard belongs to the document, and the printer is found again by its connection.
    last.remove("printer");
    last.remove("artboard");
    if app.automation_is_acting() {
        for key in DESTINATION_KEYS {
            match app.ui.label_print["last"].get(key) {
                Some(before) => last.insert(key.into(), before.clone()),
                None => last.remove(key),
            };
        }
    }
    let mut printers = remembered(app);
    if printer && let Some(id) = printer_id(fields) {
        let mut settings: Map<String, Value> =
            last.iter().filter(|(k, _)| PRINTER_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        settings.insert("id".into(), json!(id));
        printers.retain(|p| p.get("id") != Some(&json!(id)));
        printers.insert(0, settings);
        printers.truncate(MAX_PRINTERS);
    }
    app.ui.label_print = json!({ "last": last, "printers": printers });
    if printer && let Some(id) = printer_id(fields) {
        let names = printer_names(app);
        if let Some(open) = app.label_print.open.as_mut() {
            open.shown.lock().unwrap_or_else(PoisonError::into_inner).printers = names;
            open.printer.clone_from(&id);
        }
        set_field(app, "printer", Some(FieldValue::Text(id)));
    }
}

/// Done: keeps the settings. Refused while a send runs, since closing would cancel it.
fn confirm(app: &mut VectorcraftApp, fields: &DialogFields) -> Result<(), String> {
    if app.label_print.open.as_ref().is_some_and(|o| o.sending.is_some()) {
        return Err(DONE_WHILE_SENDING.into());
    }
    let fields = synced(app, fields.clone());
    remember(app, &fields, false);
    Ok(())
}

/// Dry Run: shows the commands of the job that Send would send, and keeps the settings.
pub(crate) fn dry_run(app: &mut VectorcraftApp) -> Result<Value, String> {
    let fields = fields_of(app).filter(|_| app.label_print.open.is_some()).ok_or("Print Label is not open")?;
    let fields = synced(app, fields);
    let p = label_params(app, &fields);
    let (reply, _) = shown_job(app, &p)?;
    remember(app, &fields, false);
    let commands = reply["transcript"].as_array().map(Vec::as_slice).unwrap_or_default();
    let first = commands.get(..SHOWN_LINES).unwrap_or(commands);
    let excerpt = json!({"lines": commands.len(), "bytes": reply["bytes"], "transcript": first});
    set_field(app, TRANSCRIPT, Some(FieldValue::Json(excerpt)));
    let made = preview_key(app, &p);
    if let Some(open) = app.label_print.open.as_mut() {
        open.transcript = made;
        open.refused = None;
    }
    Ok(reply)
}

/// The job that prints the label of the params `p` as the preview shows it, after what
/// labelPrint.dryRun returns for that label. The label is drawn only when it is not the one shown, so a linked
/// file that has changed since does not change what prints.
fn shown_job(app: &mut VectorcraftApp, p: &Value) -> Result<(Value, Job), String> {
    show_picture(app, p);
    let open = app.label_print.open.as_ref().ok_or("Print Label is not open")?;
    if let Some(error) = &open.error {
        return Err(error.clone());
    }
    let label = open.label.as_ref().ok_or("no document")?;
    let job = labelprint::program(label, p).map_err(|e| e.to_string())?;
    Ok((labelprint::described(label, &job), job))
}

/// Where `fields` send the label. An error names a value that is missing or out of range.
#[cfg(not(target_arch = "wasm32"))]
fn connection(fields: &DialogFields) -> Result<vectorcraft_label_print::device::Connection, String> {
    use vectorcraft_label_print::device::{BAUDS, Connection, Flow};
    let text = |key: &str| fields.text(key).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    if fields.text("connection") != Some("serial") {
        return Ok(Connection::Network { address: text("address").ok_or("enter the printer's network address")? });
    }
    let baud = u32::try_from(fields.int("baud").unwrap_or(DEFAULT_BAUD)).ok().filter(|b| BAUDS.contains(b));
    Ok(Connection::Serial {
        path: text("serialPort").ok_or("enter the serial port the printer is on")?,
        baud: baud.ok_or("the serial speed must be from 1,200 to 921,600 bits per second")?,
        flow: fields.text("flow").and_then(Flow::from_id).unwrap_or_default(),
    })
}

/// Print Label: starts sending the label in the background and remembers the printer. An error when a send
/// already runs, a value is missing, or the label is refused.
#[cfg(not(target_arch = "wasm32"))]
fn start_send(app: &mut VectorcraftApp) -> Result<(), String> {
    use vectorcraft_label_print::device::Connection;
    let fields = fields_of(app).filter(|_| app.label_print.open.is_some()).ok_or("Print Label is not open")?;
    let connection = connection(&fields)?;
    let to = match &connection {
        Connection::Network { address } => address.clone(),
        Connection::Serial { path, .. } => path.clone(),
    };
    let p = label_params(app, &fields);
    let (_, job) = shown_job(app, &p)?;
    remember(app, &fields, true);
    let control = Arc::new(Control::default());
    let (tell, done) = mpsc::channel();
    let shared = Arc::clone(&control);
    let ctx = app.ui_ctx.clone();
    let thread = std::thread::Builder::new()
        .name("vectorcraft-label-send".into())
        .spawn(move || {
            let sent = vectorcraft_label_print::send::send(|| connection.open(&shared), &job, &shared).map_err(|e| e.to_string());
            // The dialog may have closed, and the receiver with it.
            let _ = tell.send(sent);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        })
        .map_err(|e| e.to_string())?;
    if let Some(open) = app.label_print.open.as_mut() {
        open.sending = Some(Sending { control, to, done, thread: Some(thread) });
    }
    set_field(app, SENT, None);
    show_sending(app);
    Ok(())
}

/// The web build reaches no printer, so Print Label starts nothing.
#[cfg(target_arch = "wasm32")]
fn start_send(_: &mut VectorcraftApp) -> Result<(), String> {
    Ok(())
}

/// Print Label, Cancel Printing or Stop Waiting, whichever the button showed: starts a send and shows
/// why it could not start, cancels the running one, or ends its wait for the printer.
/// Automation may cancel before commit. Starting a send and stopping the wait require a person.
fn send_pressed(app: &mut VectorcraftApp) {
    let fields = fields_of(app);
    let shown = fields.as_ref().and_then(shown_stage);
    if let Some(sending) = app.label_print.open.as_ref().and_then(|o| o.sending.as_ref()) {
        match shown {
            Some("closing") if app.automation_is_acting() => app.status(STOP_BY_PERSON),
            Some("closing") => sending.control.stop_waiting(),
            _ => sending.control.cancel(),
        }
        return;
    }
    let refused = if app.automation_is_acting() {
        app.status(SEND_BY_PERSON.to_string());
        Err(SEND_BY_PERSON.to_string())
    } else {
        start_send(app)
    };
    if let Err(message) = refused {
        set_field(app, SENT, Some(FieldValue::Json(json!({"ok": false, "message": message}))));
    }
}

fn stage_id(stage: Stage) -> &'static str {
    match stage {
        Stage::Opening => "opening",
        Stage::Sending => "sending",
        Stage::Closing => "closing",
    }
}

/// Shows the running send's stage and progress in the open dialog, or its result once it has ended.
fn show_sending(app: &mut VectorcraftApp) {
    let Some(sending) = app.label_print.open.as_mut().and_then(|o| o.sending.as_mut()) else { return };
    let (sent, total) = sending.control.progress();
    let (stage, canceled) = (stage_id(sending.control.stage()), sending.control.canceled());
    let to = sending.to.clone();
    let result = match sending.done.try_recv() {
        Ok(result) => result,
        Err(mpsc::TryRecvError::Empty) => {
            let progress = json!({"stage": stage, "to": to, "sent": sent, "total": total, "canceled": canceled});
            let shown = fields_of(app).and_then(|f| f.get(SENDING).cloned());
            let same_stage = matches!(&shown, Some(FieldValue::Json(s)) if s["stage"] == progress["stage"]);
            if !same_stage && let Some(ctx) = &app.ui_ctx {
                announce(ctx, stage_text(&progress), Politeness::Polite);
            }
            set_field(app, SENDING, Some(FieldValue::Json(progress)));
            return;
        }
        Err(mpsc::TryRecvError::Disconnected) => Err(STOPPED.to_string()),
    };
    if let Some(thread) = sending.thread.take() {
        // The thread has sent its result, so it ends at once.
        let _ = thread.join();
    }
    // The send may have gone on after the progress was read.
    let (started, (sent, total)) = (sending.control.started(), sending.control.progress());
    if let Some(open) = app.label_print.open.as_mut() {
        open.sending = None;
    }
    set_field(app, SENDING, None);
    let reply = match result {
        Ok(sent) => json!({"ok": true, "to": to, "bytes": sent.bytes, "confirmed": sent.confirmed}),
        Err(message) => json!({"ok": false, "to": to, "message": message, "sent": sent, "total": total, "started": started}),
    };
    set_field(app, SENT, Some(FieldValue::Json(reply)));
}

/// Waits for the running send to end, for tests: the send's own thread is the handshake.
#[cfg(test)]
fn wait_for_send(app: &mut VectorcraftApp) {
    if let Some(thread) = app.label_print.open.as_mut().and_then(|o| o.sending.as_mut()).and_then(|s| s.thread.take()) {
        let _ = thread.join();
    }
}

/// Loads the settings of a remembered printer that `fields` newly choose, but for the fields that
/// the request which chose it also names, and sets Printer to New Printer when the connection no
/// longer leads to the one chosen. Returns the dialog's updated fields.
fn synced(app: &mut VectorcraftApp, mut fields: DialogFields) -> DialogFields {
    let named = app.dialogs().and_then(|d| d.with(|h| h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.take_named())));
    let named = named.unwrap_or_default();
    let Some(open) = app.label_print.open.as_ref() else { return fields };
    let (shown, before) = (Arc::clone(&open.shown), open.printer.clone());
    let mut printer = fields.text("printer").unwrap_or(NEW).to_string();
    let mut changed: Vec<(&str, Option<FieldValue>)> = Vec::new();
    if printer != before && printer != NEW {
        let Some(saved) = remembered(app).into_iter().find(|p| p.get("id").and_then(Value::as_str) == Some(printer.as_str())) else {
            return fields;
        };
        let probe = form::fields_of(&rows(&shown, &fields), &saved);
        let loaded = form::fields_of(&rows(&shown, &probe), &saved);
        let keys = PRINTER_KEYS.into_iter().filter(|key| !named.iter().any(|n| n == key));
        changed.extend(keys.map(|key| (key, loaded.get(key).cloned())));
    } else if printer != NEW && printer_id(&fields).as_deref() != Some(printer.as_str()) {
        printer = NEW.to_string();
        changed.push(("printer", Some(FieldValue::Text(printer.clone()))));
    }
    for (key, value) in changed {
        match &value {
            Some(v) => fields.set(key, v.clone()),
            None => {
                fields.remove(key);
            }
        }
        set_field(app, key, value);
    }
    if let Some(open) = app.label_print.open.as_mut() {
        open.printer = printer;
    }
    fields
}

/// Before each `ui.dialog.set`: loads a printer that an earlier request chose.
pub(crate) fn sync(app: &mut VectorcraftApp) {
    if app.label_print.open.is_some()
        && let Some(fields) = fields_of(app)
    {
        synced(app, fields);
    }
}

/// Once per frame while Print Label is open: answers Dry Run and Print Label, and makes the label again
/// when the fields, the selection or the document have changed.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    follow_closing(app);
    let Some(open) = app.label_print.open.take() else { return };
    let action = app.dialogs().and_then(|d| d.with(|h| h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.take_action())));
    let (Some(action), Some(fields)) = (action, fields_of(app)) else {
        close(app, open);
        return;
    };
    open.shown.lock().unwrap_or_else(PoisonError::into_inner).artboards = artboard_names(app);
    app.label_print.open = Some(open);
    let fields = synced(app, fields);
    // A Dry Run refusal stays shown when the label is made again in the same frame.
    let mut refused = None;
    match action.as_deref() {
        Some(DRY_RUN) => refused = dry_run(app).err(),
        Some(SEND) => send_pressed(app),
        _ => {}
    }
    show_sending(app);
    if app.label_print.open.as_ref().is_some_and(|o| o.sending.is_some()) {
        ctx.request_repaint_after(SEND_REDRAW);
    }
    let p = label_params(app, &fields);
    show_label(app, &p, refused);
}

/// Shows the label of the params `p`, and `refused`, why a Dry Run of them failed, until a setting
/// changes.
fn show_label(app: &mut VectorcraftApp, p: &Value, refused: Option<String>) {
    let key = preview_key(app, p);
    let Some(open) = app.label_print.open.as_mut() else { return };
    let stale = open.transcript.is_some() && open.transcript != key;
    if stale {
        open.transcript = None;
    }
    if let Some(message) = refused {
        open.refused = Some((message, key));
    } else if open.refused.as_ref().is_some_and(|(_, made_from)| *made_from != key) {
        open.refused = None;
    }
    if stale {
        set_field(app, TRANSCRIPT, None);
    }
    show_picture(app, p);
    let Some(open) = app.label_print.open.as_ref() else { return };
    let error = open.refused.as_ref().map(|(message, _)| message).or(open.error.as_ref()).cloned();
    if fields_of(app).is_some_and(|f| f.text(ERROR) != error.as_deref()) {
        set_field(app, ERROR, error.map(FieldValue::Text));
    }
}

/// Draws the label of the params `p` when it is not the one shown.
fn show_picture(app: &mut VectorcraftApp, p: &Value) {
    // The copies change nothing of the picture.
    let mut p = p.clone();
    if let Some(keys) = p.as_object_mut() {
        keys.remove("copies");
    }
    let key = preview_key(app, &p);
    let Some(open) = app.label_print.open.as_mut() else { return };
    if key.is_some() && open.made == key {
        return;
    }
    let (no_document, shown) = (key.is_none(), Arc::clone(&open.shown));
    open.made = key;
    // The label shown before belongs to other settings, or to a document that has closed.
    let made = if no_document { Ok(None) } else { app.session.with_layout_now(|s| labelprint::made(s, &p)).map(Some) };
    let (preview, error) = match made {
        Ok(made) => (made, None),
        Err(e) => (None, Some(e.to_string())),
    };
    let numbers = preview.as_ref().map(|made| {
        FieldValue::Json(json!({
            "width": made.label.width(), "length": made.label.length(), "blank": made.label.black() == 0, "warnings": made.warnings,
        }))
    });
    app.label_print.pictures += 1;
    let image = preview.as_ref().map_or_else(|| ColorImage::filled([1, 1], Color32::TRANSPARENT), |m| dots_image(&m.label));
    shown.lock().unwrap_or_else(PoisonError::into_inner).picture = Some((app.label_print.pictures, Arc::new(image)));
    set_field(app, PREVIEW, numbers);
    if let Some(open) = app.label_print.open.as_mut() {
        open.label = preview;
        open.error = error;
    }
}

/// The dots of `label` as a picture, black on white paper. A label longer than
/// [`MAX_PREVIEW_SIDE`] is drawn smaller, each pixel the average of its dots.
fn dots_image(label: &Bitmap) -> ColorImage {
    let step = label.width().max(label.length()).div_ceil(MAX_PREVIEW_SIDE).max(1);
    let (width, height) = (label.width().div_ceil(step), label.length().div_ceil(step));
    let shade = |px: u32, py: u32| {
        let black = (0..step * step).filter(|i| label.dot(px * step + i % step, py * step + i / step)).count();
        Color32::from_gray((255 - black * 255 / (step as usize * step as usize)) as u8)
    };
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).map(|(x, y)| shade(x, y)).collect();
    ColorImage::new([width as usize, height as usize], pixels)
}

/// The preview row: the label's dots, its size and warnings or the reason it is refused, the send,
/// and the last Dry Run's commands.
fn preview_ui(ui: &mut egui::Ui, fields: &mut DialogFields, shown: &Mutex<Shown>) -> egui::Response {
    let json = |key: &str| match fields.get(key) {
        Some(FieldValue::Json(v)) => Some(v.clone()),
        _ => None,
    };
    let (preview, transcript, sending, sent) = (json(PREVIEW), json(TRANSCRIPT), json(SENDING), json(SENT));
    let error = fields.text(ERROR).map(|e| crate::i18n::message(crate::i18n::current(), e));
    let picture = shown.lock().unwrap_or_else(PoisonError::into_inner).picture.clone();
    Stack::new()
        .show(ui, |ui, _| {
            if let (Some(p), Some((number, image))) = (&preview, &picture) {
                Picture::new(tl!("Label Preview"), 0, || ColorImage::clone(image))
                    .revision(Revision::new(*number))
                    .extent(PictureSize::Thumb(ThumbSize::Large))
                    .show(ui);
                let size = [("width", &*p["width"].to_string()), ("length", &*p["length"].to_string())];
                Text::new(crate::i18n::fmt(tl!("The label is {width} × {length} dots."), &size)).show(ui);
                if p["blank"] == json!(true) {
                    Notice::new(Tone::Warn, tl!("The label is blank: nothing on it is dark enough to print.").to_string())
                        .layout(NoticeLayout::Inline)
                        .show(ui);
                }
                for warning in p["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), warning)).layout(NoticeLayout::Inline).show(ui);
                }
            }
            if let Some(e) = &error {
                Notice::new(Tone::Bad, e.clone()).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
            send_ui(ui, sending.as_ref(), sent.as_ref());
            if let Some(t) = &transcript {
                transcript_ui(ui, t);
            }
        })
        .output
}

/// The commands of the Dry Run that `t`, the `__transcript` field, tells of.
fn transcript_ui(ui: &mut egui::Ui, t: &Value) {
    let first: Vec<&str> = t["transcript"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let more = t["lines"].as_u64().unwrap_or(0).saturating_sub(first.len() as u64);
    let counts = [("lines", &*t["lines"].to_string()), ("bytes", &*t["bytes"].to_string())];
    Text::new(crate::i18n::fmt(tl!("Dry run: {lines} commands, {bytes} bytes. Nothing was sent."), &counts)).show(ui);
    let mut code = first.join("\n");
    if more > 0 {
        code.push('\n');
        code.push_str(&crate::i18n::fmt(tl!("… {n} more lines"), &[("n", &more.to_string())]));
    }
    Stack::new().scroll(Scroll::vertical()).room_height(160.0).show(ui, |ui, _| {
        SelectableText::new(tl!("Commands"), &code).mono().multiline().show(ui);
    });
}

/// What the running send `s`, the `__sending` field, does now.
fn stage_text(s: &Value) -> String {
    let printer = s["to"].as_str().unwrap_or_default();
    match s["stage"].as_str().unwrap_or_default() {
        "sending" => {
            let counts = [("printer", printer), ("sent", &*s["sent"].to_string()), ("total", &*s["total"].to_string())];
            crate::i18n::fmt(tl!("Sending to {printer}: {sent} of {total} bytes."), &counts)
        }
        "closing" if s["canceled"] == json!(true) => crate::i18n::fmt(
            tl!("Canceled. Waiting for {printer} to drop the label. Stop Waiting can leave a part of it in the printer."),
            &[("printer", printer)],
        ),
        "closing" => {
            let text = tl!("The label was sent to {printer}. The printer may still be taking the end. Stop Waiting can cut it off.");
            crate::i18n::fmt(text, &[("printer", printer)])
        }
        _ => crate::i18n::fmt(tl!("Connecting to {printer}…"), &[("printer", printer)]),
    }
}

/// What a send shows on the desktop: that it is experimental, then the running send's stage and
/// progress, or how the last send ended.
fn send_ui(ui: &mut egui::Ui, sending: Option<&Value>, sent: Option<&Value>) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    Notice::new(Tone::Info, tl!("Sending to a label printer is experimental: it has not been tried on a printer yet.").to_string())
        .layout(NoticeLayout::Inline)
        .show(ui);
    if let Some(s) = sending {
        let (done, total) = (s["sent"].as_u64().unwrap_or(0), s["total"].as_u64().unwrap_or(0));
        Text::new(stage_text(s)).show(ui);
        Progress::new(if total == 0 { 0.0 } else { done as f32 / total as f32 }).label(tl!("Label Sent")).show(ui);
    } else if let Some(s) = sent {
        let printer = s["to"].as_str();
        if s["ok"] == json!(true) {
            let confirmed = s["confirmed"] == json!(true);
            let text = filled_sent_text(tl!(sent_text(confirmed)), printer.unwrap_or_default(), s["bytes"].as_u64().unwrap_or(0));
            let tone = if confirmed { Tone::Good } else { Tone::Warn };
            Notice::new(tone, text).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            return;
        }
        let message = crate::i18n::message(crate::i18n::current(), s["message"].as_str().unwrap_or_default());
        let message = printer.map_or_else(|| message.clone(), |printer| format!("{printer}: {message}"));
        Notice::new(Tone::Bad, message).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
        if s["started"] == json!(true) {
            Notice::new(Tone::Warn, tl!(PART_RECEIVED).to_string()).layout(NoticeLayout::Inline).show(ui);
        }
    }
}

#[cfg(test)]
mod tests;
