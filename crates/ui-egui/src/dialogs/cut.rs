//! File › Cut…: sets up a vinyl cutter or pen plotter job for the selected paths and shows its
//! toolpaths on the media as the fields change.
//!
//! Fields: `machine` (a `cut.machines` id), `language`, `tool`, `toolCondition`, `toolSpeed`,
//! `toolForce`, `toolAcceleration`, `bladeOffset` and `toolDepth` (each shown only where the
//! machine's language sets it, the depth only for a tool with a depth range; unset, the machine
//! sets it), `passes`, `overcut` (mm), `origin` (`corner` | `center`), `positionX` and `positionY`
//! (mm from the media's top-left corner), `scale` (%), `rotation` (degrees), `mirrorHorizontal`,
//! `mirrorVertical`, `copies`, `columns` (unset: one row), `spacing` (mm), `mediaWidth` and
//! `mediaLength` (mm; unset: the machine's), and `path` (set by automation: the file OK writes
//! without asking). On the desktop, the Connection rows say where Send sends the job:
//! `connection` (`usb` | `serial` | `network` | `file`), `usbDevice` (`first`: the one connected
//! cutter with the machine's USB ids, a cutter's USB location as listed when the dialog opened, or
//! `missing`, shown while the remembered cutter is not connected),
//! `serialPort`, `baud` and `flow` (`none` | `software` | `hardware`: how a serial plotter holds back
//! data), `address` (`host` or `host:port`; port 9100 by default) and
//! `devicePath`. For a GCC machine, the Cutter Panel rows
//! read the cutter's panel settings over that connection and write them back: `panelBladeOffset`
//! (`keep`, or an offset the panel lists, in micrometers), `panelForce` (grams), `panelQuality`,
//! `panelSmoothing` and `panelAutoUnroll` (places in the panel's lists, from 0); unset, a setting
//! is left as the panel has it. The `preview` row draws `cut.preview`'s
//! toolpaths, which [`pump`] runs again whenever the fields, the selection or the document change,
//! and shows the program text of the last Dry Run and the progress or result of Send.
//!
//! OK (Export Cut File) asks where to save and runs `cut.export`; Dry Run (`ui.cutDryRun`) runs
//! `cut.dryRun`. Send writes the program `cut.export` would write to the connection in the
//! background. Cancel Send sends no more of the job and ends it with the head lifted. While the cutter
//! takes the end of a job, whole or canceled, the button is Stop Waiting, which closes the connection.
//! Send is a desktop button started by the person at the keyboard. Export Cut File waits for the send
//! to finish. Closing the dialog cancels the send; the status line says how far it got, and how it
//! ended once it has. Export Cut File, Dry Run
//! and Send remember each machine's settings and connection in preferences, and choosing a machine
//! loads them. Automation's Export Cut File and Dry Run leave the machine that Cut opens with and the
//! remembered connections as they are.
//!
//! Read Panel Settings and Write Panel Settings are buttons only too, like Send: only the person at
//! the keyboard reads or writes a cutter's panel, in the background, and never while a job is being
//! sent. The panel settings are not remembered. Changing the machine or connection clears them
//! and cancels any pending panel request. A write that may still finish is shown with its original destination.

use std::sync::{Arc, Weak, mpsc};

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
#[cfg(not(target_arch = "wasm32"))]
use craft::ui::contract::Props as _;
use craft::ui::contract::{Bind, Politeness, Scroll, Show as _, ShowContainer as _};
use craft::ui::dialog::dialog_id;
use craft::ui::display::{Picture, PictureSize, Progress, Text};
#[cfg(not(target_arch = "wasm32"))]
use craft::ui::layout_components::Row;
use craft::ui::layout_components::Stack;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::primitives::{ContentPainterCx, StrokeWidth};
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::SelectableText;
use egui::{Color32, Rect, Stroke, pos2};
use serde_json::{Map, Value, json};
use vectorcraft_cut::send::{SendError, Sent};
use vectorcraft_doc::Selection;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_ui_dialogs::drawing_options::{check_param, choice_param};

use super::form;
use super::host::open_held;
use crate::{VectorcraftApp, io};

/// The dialog kind of Cut.
pub const KIND: &str = "cut";

/// The footer action of Dry Run.
const DRY_RUN: &str = "dryRun";
/// The stable footer key for Send, Cancel Send and Stop Waiting, and the action for Send.
const SEND: &str = "send";
/// The actions of Cancel Send and Stop Waiting for the current job.
const CANCEL_SEND: &str = "cancelSend";
const STOP_SEND: &str = "stopSend";
/// What a running send is doing: `{stage, sent, total, stalled}`, with `to` as in [`SENT`].
const SENDING: &str = "__sending";
const CLOSING: &str = "closing";
/// The stages in which the cutter takes the end of the job, or of a canceled job.
const CONFIRMING: &str = "confirming";
const STOPPING: &str = "stopping";
/// How the last send ended: `{ok, message}`, or `{ok, bytes}` with `confirmed: false` when the cutter
/// may not have taken the whole job. `end` is `delivered` or `missing` for a job sent in part: whether
/// the commands that lift the head went out. `to` names the cutter's address, port or USB
/// device, when one was chosen, and `file` the file or device written to.
const SENT: &str = "__sent";
/// The cutter that a send of a Cut closed before still goes to, as in [`SENT`], while it runs.
const EARLIER: &str = "__earlier";
/// The row action of Stop Waiting for that send.
const STOP_EARLIER: &str = "stopEarlier";
/// The destination that automation chose in the open dialog, until the person changes it.
const CHANGED: &str = "__connectionChanged";
/// The `usbDevice` value that sends to the one connected cutter with the chosen machine's USB ids
/// ([`vectorcraft_cut::device::default_usb_cutter`]).
#[cfg(not(target_arch = "wasm32"))]
const FIRST_CUTTER: &str = "first";
/// The `usbDevice` value of a remembered cutter with a serial number that is not connected. It sends
/// nowhere, and is offered only while it is chosen.
#[cfg(not(target_arch = "wasm32"))]
const MISSING_CUTTER: &str = "missing";
/// Why a send to [`MISSING_CUTTER`] does not start.
#[cfg(not(target_arch = "wasm32"))]
const CUTTER_IS_MISSING: &str = "the cutter used last is not connected: connect it and open Cut again, or choose another cutter";
/// The serial speed by default, bits per second.
#[cfg(not(target_arch = "wasm32"))]
const DEFAULT_BAUD: i64 = 9600;
/// Why the Flatpak app offers no serial port.
#[cfg(not(target_arch = "wasm32"))]
const SERIAL_IN_FLATPAK: &str = tl_later!("The Flatpak app cannot use serial ports. Use the Network connection instead.");
/// How often the dialog draws again while a send runs.
const SEND_REDRAW: std::time::Duration = std::time::Duration::from_millis(100);
/// Why Send pressed by automation starts nothing.
const SEND_BY_PERSON: &str = "Only the person at the keyboard can send a job to a cutter";
/// Why Export Cut File waits while a send runs.
const EXPORT_WHILE_SENDING: &str = "a job is being sent: wait for it to end, or cancel it, before exporting the cut file";

/// The row action of Read Panel Settings.
const PANEL_READ: &str = "panelRead";
/// The row action of Write Panel Settings.
const PANEL_WRITE: &str = "panelWrite";
/// The row action of Stop Waiting while Write Panel Settings runs.
const PANEL_STOP: &str = "panelStop";
/// A panel request that runs, `{running: <action>}`, or how the last one ended: `{ok, action,
/// message}`, with `model`, `media` (`[width, length]`, mm) and `unread` after a read, and `confirmed`
/// as in [`SENT`] after a write.
const PANEL: &str = "__panel";
/// A write for a previous destination or a closed dialog, with its original destination in `to`.
const EARLIER_PANEL: &str = "__earlierPanel";
/// The panel setting rows, which are not remembered.
const PANEL_KEYS: [&str; 5] = ["panelBladeOffset", "panelForce", "panelQuality", "panelSmoothing", "panelAutoUnroll"];
/// The `panelBladeOffset` value that leaves the panel's blade offset as it is.
#[cfg(not(target_arch = "wasm32"))]
const KEEP: &str = "keep";
/// Why a panel button pressed by automation reads or writes nothing.
const PANEL_BY_PERSON: &str = "Only the person at the keyboard can read or write a cutter's panel settings";
/// Why a panel button waits while a send runs, and Send while a panel request runs.
#[cfg(not(target_arch = "wasm32"))]
const PANEL_WHILE_SENDING: &str = "a job is being sent: wait for it to end, or cancel it, before reading or writing the cutter's panel";
#[cfg(not(target_arch = "wasm32"))]
const SEND_WHILE_PANEL: &str = "the cutter's panel is being read or written: wait for it to end before sending";

/// The field the preview row reads: `cut.preview`'s reply for the fields as they stand.
const PREVIEW: &str = "__preview";
/// Why `cut.preview` refused the fields.
const ERROR: &str = "__error";
/// The last Dry Run's reply.
const TRANSCRIPT: &str = "__transcript";
/// The file OK writes without asking, when automation sets it.
const PATH: &str = "path";

/// The connection fields, which each machine keeps for itself in the preferences too.
const CONNECTION_KEYS: [&str; 7] = ["connection", "usbDevice", "serialPort", "baud", "flow", "address", "devicePath"];
/// The name that the cutter at `usbDevice` was listed by, kept beside it in the preferences: the
/// system can give the same USB location to another cutter later.
const USB_NAME: &str = "usbName";
/// What tells the cutter at `usbDevice` from another of its model, kept beside it in the preferences
/// when the cutter reports a serial number.
const USB_SERIAL: &str = "usbSerial";
/// `true` beside [`USB_SERIAL`] when another connected cutter reported the same number, which then does
/// not tell the cutter without its USB location.
const USB_SERIAL_SHARED: &str = "usbSerialShared";

/// The fields each machine keeps for itself in the preferences.
fn machine_keys() -> impl Iterator<Item = &'static str> {
    TOOL_KEYS.into_iter().chain(CONNECTION_KEYS)
}

/// The tool settings each machine keeps for itself in the preferences.
const TOOL_KEYS: [&str; 12] = [
    "language",
    "tool",
    "toolCondition",
    "toolSpeed",
    "toolForce",
    "toolAcceleration",
    "bladeOffset",
    "toolDepth",
    "passes",
    "overcut",
    "mediaWidth",
    "mediaLength",
];

/// The program lines the dialog shows of a Dry Run.
const SHOWN_LINES: usize = 500;

/// The toolpaths whose start points the cut order lists.
const ORDER_SHOWN: usize = 12;

/// The machine used when none was used before: the first of `cut.machines`.
const FIRST_USE: &str = "generic-hpgl";

/// The time estimate's speed, mm per second: `cut.preview`'s default.
const ESTIMATE_SPEED: &str = "100";

/// The preview's media, white like paper.
const MEDIA_PAPER: Color32 = Color32::WHITE;
/// The media's edges, a mid gray on the paper.
const MEDIA_EDGE: Color32 = Color32::from_gray(160);
/// The head-up moves, a light gray under the cuts.
const TRAVEL_INK: Color32 = Color32::from_gray(190);
/// The first path cut, blue: the paths shade to [`LAST_CUT`] in cut order.
const FIRST_CUT: Color32 = Color32::from_rgb(20, 90, 200);
/// The last path cut, red.
const LAST_CUT: Color32 = Color32::from_rgb(210, 40, 40);

/// A machine as `cut.machines` lists it.
#[derive(Clone, Debug, Default)]
struct MachineRow {
    id: String,
    name: String,
    languages: Vec<String>,
    tools: Vec<String>,
    speed: Option<(f64, f64)>,
    force: Option<(f64, f64)>,
    acceleration: Option<(f64, f64)>,
    /// The tool conditions a program selects, numbered from 1.
    conditions: Option<f64>,
    media_width: Option<f64>,
    file_extension: Option<String>,
    notes: String,
    verified: bool,
    /// How its network port takes jobs, and what to do on the machine before one is sent over it.
    #[cfg(not(target_arch = "wasm32"))]
    network: Option<vectorcraft_cut::Network>,
    #[cfg(not(target_arch = "wasm32"))]
    network_notes: String,
}

/// A language as `cut.machines` lists it.
#[derive(Clone, Debug, Default)]
struct LanguageRow {
    id: String,
    name: String,
    extension: String,
    speed: bool,
    force: bool,
    acceleration: bool,
    condition: bool,
    blade_offset: bool,
    depth: bool,
}

/// A USB cutter that was connected when the dialog opened.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, Default)]
struct UsbCutter {
    /// Its USB location.
    at: String,
    name: String,
    /// What tells it from another of its model, when it reports a serial number.
    serial: Option<String>,
}

/// What `cut.machines` lists, read once when the dialog opens.
#[derive(Debug, Default)]
struct Catalog {
    machines: Vec<MachineRow>,
    languages: Vec<LanguageRow>,
    /// Tool ids and names.
    tools: Vec<(String, String)>,
    /// Tool ids and the blade depths each takes, for the tools whose depth the machine sets.
    depths: Vec<(String, (f64, f64))>,
    /// The USB cutters connected when the dialog opened.
    #[cfg(not(target_arch = "wasm32"))]
    usb: Vec<UsbCutter>,
    /// The first serial port found when the dialog opened.
    #[cfg(not(target_arch = "wasm32"))]
    serial: Option<String>,
    /// Whether the app runs in a Flatpak, which reaches no serial port.
    #[cfg(not(target_arch = "wasm32"))]
    flatpak: bool,
}

impl Catalog {
    fn read(reply: &Value) -> Self {
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let ids = |v: &Value| v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        let range = |v: &Value| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?));
        let rows = |k: &str| reply[k].as_array().cloned().unwrap_or_default();
        Self {
            machines: rows("machines")
                .iter()
                .map(|m| MachineRow {
                    id: text(m, "id"),
                    name: text(m, "name"),
                    languages: ids(&m["languages"]),
                    tools: ids(&m["tools"]),
                    speed: range(&m["speed"]),
                    force: range(&m["force"]),
                    acceleration: range(&m["acceleration"]),
                    conditions: m["conditions"].as_f64(),
                    media_width: m["mediaWidth"].as_f64(),
                    file_extension: m["fileExtension"].as_str().map(str::to_string),
                    notes: text(m, "notes"),
                    verified: m["verified"].as_bool().unwrap_or(false),
                    #[cfg(not(target_arch = "wasm32"))]
                    network: m["network"].as_str().and_then(vectorcraft_cut::Network::from_id),
                    #[cfg(not(target_arch = "wasm32"))]
                    network_notes: text(m, "networkNotes"),
                })
                .collect(),
            languages: rows("languages")
                .iter()
                .map(|l| LanguageRow {
                    id: text(l, "id"),
                    name: text(l, "name"),
                    extension: text(l, "extension"),
                    speed: l["setsSpeed"].as_bool().unwrap_or(false),
                    force: l["setsForce"].as_bool().unwrap_or(false),
                    acceleration: l["setsAcceleration"].as_bool().unwrap_or(false),
                    condition: l["setsCondition"].as_bool().unwrap_or(false),
                    blade_offset: l["setsBladeOffset"].as_bool().unwrap_or(false),
                    depth: l["setsDepth"].as_bool().unwrap_or(false),
                })
                .collect(),
            tools: rows("tools").iter().map(|t| (text(t, "id"), text(t, "name"))).collect(),
            depths: rows("tools").iter().filter_map(|t| Some((text(t, "id"), range(&t["depth"])?))).collect(),
            #[cfg(not(target_arch = "wasm32"))]
            usb: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            serial: None,
            #[cfg(not(target_arch = "wasm32"))]
            flatpak: false,
        }
    }

    /// The blade depths the tool `fields` choose takes in `language`; `None` when the program sets
    /// no depth for it.
    fn depth(&self, machine: &MachineRow, language: &LanguageRow, fields: &DialogFields) -> Option<(f64, f64)> {
        let tool = chosen_tool(machine, fields)?;
        if !language.depth {
            return None;
        }
        self.depths.iter().find(|(id, _)| id == tool).map(|(_, r)| *r)
    }

    /// Adds the USB cutters and serial ports connected now. A listing the system refuses lists
    /// nothing.
    #[cfg(not(target_arch = "wasm32"))]
    fn with_ports(mut self) -> Self {
        use vectorcraft_cut::device::{self, Connection};
        self.usb = device::usb_cutters()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|f| match f.connection {
                Connection::Usb { location: Some(at), .. } => Some(UsbCutter { at, name: f.name, serial: f.serial }),
                _ => None,
            })
            .collect();
        self.flatpak = device::in_flatpak();
        self.serial = device::serial_ports(DEFAULT_BAUD as u32).unwrap_or_default().into_iter().next().map(|f| f.name);
        self
    }

    /// The USB cutter listed at the location `at`.
    #[cfg(not(target_arch = "wasm32"))]
    fn usb_at(&self, at: &str) -> Option<&UsbCutter> {
        self.usb.iter().find(|cutter| cutter.at == at)
    }

    /// The location of the USB cutter that the connection `saved` was remembered with, if it is listed.
    /// One with a serial number is found wherever it is plugged in. One without, and one that shares its
    /// serial number with another, has to be listed at the same location by the same name.
    #[cfg(not(target_arch = "wasm32"))]
    fn remembered_usb(&self, saved: &Map<String, Value>) -> Option<&str> {
        let text = |key: &str| saved.get(key).and_then(Value::as_str);
        let serial = text(USB_SERIAL);
        let shared = saved.get(USB_SERIAL_SHARED).and_then(Value::as_bool) == Some(true);
        if let Some(serial) = serial.filter(|_| !shared) {
            let mut same = self.usb.iter().filter(|cutter| cutter.serial.as_deref() == Some(serial));
            if let (Some(only), None) = (same.next(), same.next()) {
                return Some(&only.at);
            }
        }
        let cutter = self.usb_at(text("usbDevice")?)?;
        let same = Some(cutter.name.as_str()) == text(USB_NAME) && (serial.is_none() || cutter.serial.as_deref() == serial);
        same.then_some(cutter.at.as_str())
    }

    /// The machine `fields` choose, else the first.
    fn machine(&self, fields: &DialogFields) -> Option<&MachineRow> {
        let id = fields.text("machine");
        self.machines.iter().find(|m| Some(m.id.as_str()) == id).or_else(|| self.machines.first())
    }

    /// The language `fields` choose when `machine` reads it, else the machine's first.
    fn language(&self, machine: &MachineRow, fields: &DialogFields) -> Option<&LanguageRow> {
        let id = fields.text("language").filter(|id| machine.languages.iter().any(|l| l == id)).or(machine.languages.first().map(String::as_str));
        self.languages.iter().find(|l| Some(l.id.as_str()) == id)
    }

    /// Whether `fields` choose a pen.
    fn pen(&self, fields: &DialogFields) -> bool {
        fields.text("tool") == Some("pen")
    }
}

/// The tool `fields` choose when `machine` holds it, else the machine's first.
fn chosen_tool<'a>(machine: &'a MachineRow, fields: &'a DialogFields) -> Option<&'a str> {
    fields.text("tool").filter(|t| machine.tools.iter().any(|m| m == t)).or(machine.tools.first().map(String::as_str))
}

/// What a preview or a Dry Run is made from: the params, the document's identity and the selection.
struct Made {
    /// The params of `cut.preview` or `cut.dryRun`.
    params: Value,
    /// The active document; held weakly so that its allocation is not reused for another document while compared.
    document: Weak<vectorcraft_doc::Document>,
    /// The selection.
    selection: Selection,
}

impl PartialEq for Made {
    fn eq(&self, other: &Self) -> bool {
        self.params == other.params && Weak::ptr_eq(&self.document, &other.document) && self.selection == other.selection
    }
}

/// What `params` are made from in the active document now.
fn preview_key(app: &VectorcraftApp, params: &Value) -> Option<Made> {
    let st = app.session.active()?;
    Some(Made { params: params.clone(), document: Arc::downgrade(&st.doc), selection: st.selection.clone() })
}

/// The open Cut dialog: what its preview and Dry Run were last made from, and the machine its fields were set up
/// for.
pub(crate) struct Open {
    catalog: Arc<Catalog>,
    /// What the shown preview was made from.
    shown: Option<Made>,
    /// What the shown Dry Run was made from.
    transcript: Option<Made>,
    /// The machine whose settings the fields hold.
    machine: Option<String>,
    /// The machine's settings the fields held when `machine` was last checked ([`sync_machine`]).
    tools: DialogFields,
    /// The send that runs, if one does.
    sending: Option<Sending>,
    /// The panel request that runs, if one does.
    panel: Option<PanelJob>,
    /// Machine and connection fields last checked for stale panel values.
    panel_target: [Option<FieldValue>; 8],
    /// Machine and connection fields last checked for a change by automation ([`note_target`]).
    target: [Option<FieldValue>; 8],
    /// A request of automation may have changed the fields since then.
    set_by_automation: bool,
}

/// What a panel request that ended well brought back. The web build starts no panel request, so
/// there the enum has no variants.
enum PanelDone {
    #[cfg(not(target_arch = "wasm32"))]
    Read(vectorcraft_cut::panel::Report),
    #[cfg(not(target_arch = "wasm32"))]
    Wrote(vectorcraft_cut::send::Receipt),
}

/// A panel read or write running in the background.
struct PanelJob {
    /// [`PANEL_READ`] or [`PANEL_WRITE`].
    action: &'static str,
    #[cfg(not(target_arch = "wasm32"))]
    target: (String, vectorcraft_cut::device::Connection),
    control: Arc<vectorcraft_cut::send::Control>,
    /// What came back, or why the request stopped, once it ends.
    done: mpsc::Receiver<Result<PanelDone, String>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A panel write that may finish after we leave its original settings.
pub(crate) struct EarlierPanel {
    job: PanelJob,
    to: String,
}

impl EarlierPanel {
    fn running_state(&self) -> FieldValue {
        FieldValue::Json(json!({"running": PANEL_WRITE, "to": self.to}))
    }
}

impl Drop for PanelJob {
    /// A panel request is canceled when its dialog closes.
    fn drop(&mut self) {
        self.control.leave();
    }
}

/// A send running in the background.
pub(crate) struct Sending {
    control: Arc<vectorcraft_cut::send::Control>,
    /// What was sent, or why the send stopped, once it ends.
    done: mpsc::Receiver<Result<Sent, SendError>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The job's warnings, the encoding's included, shown with the result.
    warnings: Vec<String>,
    /// The file or device the job is written to, for a `file` connection.
    file: Option<String>,
    /// The cutter the job goes to, as [`destination`] names it.
    to: Option<String>,
}

enum SendFailure {
    Send(SendError),
    WorkerStopped,
}

impl Drop for Sending {
    /// A send whose dialog closes is canceled, and waits for the cutter for a limited time.
    fn drop(&mut self) {
        self.control.leave();
    }
}

/// Whether a send or panel request still runs after Cut was closed.
pub(crate) fn left_running(app: &VectorcraftApp) -> bool {
    app.canceled_cut_worker.as_ref().is_some_and(|worker| !worker.is_finished())
}

/// Whether the open Cut dialog sends a job.
pub(crate) fn sends(app: &VectorcraftApp) -> bool {
    app.cut_dialog.as_ref().is_some_and(|open| open.sending.is_some())
}

/// When Cut was closed on the send or panel request that still runs ([`left_running`]).
pub(crate) fn left_since(app: &VectorcraftApp) -> Option<f64> {
    left_running(app).then_some(app.left_cut_since)
}

fn require_canceled_worker_finished(app: &mut VectorcraftApp) -> Result<(), String> {
    if left_running(app) {
        return Err(tl!("Wait for the canceled cutter operation to finish.").into());
    }
    show_left(app);
    app.canceled_cut_worker = None;
    Ok(())
}

/// Whether Cut is the only dialog open on the dialog host. A script's palettes are left out.
pub(crate) fn alone_on_host(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| {
        d.with(|h| {
            let open = h.open_dialogs();
            let mut asking = open.iter().filter(|open| open.key.as_deref() != Some(crate::script_palettes::KIND));
            asking.next().is_some_and(|first| first.id == dialog_id(KIND)) && asking.next().is_none()
        })
    })
}

/// Closes Cut when it sends a job or asks a panel, so that a Quit with no question left waits only for the
/// end of what was begun ([`left_running`]). A job whose bytes have all been taken is not canceled.
pub(crate) fn close_to_quit(app: &mut VectorcraftApp) {
    if let Some(open) = app.cut_dialog.take_if(|open| open.sending.is_some() || open.panel.is_some()) {
        if let (Some(dialogs), Some(ctx)) = (app.dialogs(), app.ui_ctx.clone()) {
            dialogs.with(|h| h.cancel_by_id(&ctx, dialog_id(KIND)));
        }
        close_open(app, open);
    }
}

fn close_open(app: &mut VectorcraftApp, mut open: Open) {
    app.left_cut_since = crate::export_progress::now(app);
    if let Some(mut sending) = open.sending.take() {
        let result = ended(&sending);
        // Cancel before taking the status snapshot. Keep the handle until the worker releases its connection.
        sending.control.leave();
        app.canceled_cut_worker = sending.thread.take();
        if let Some(result) = result {
            app.status(ended_text(&ended_state(&sending, result)));
        } else {
            app.status(closed_while_sending(&sending));
            app.left_cut_send = Some(sending);
        }
    } else if let Some(panel) = open.panel.take() {
        leave_panel(app, panel, &open.catalog);
    }
}

/// Keeps the connection guard and any write result after leaving the panel settings.
fn leave_panel(app: &mut VectorcraftApp, mut panel: PanelJob, _catalog: &Catalog) {
    panel.control.leave();
    app.canceled_cut_worker = panel.thread.take();
    app.left_cut_since = crate::export_progress::now(app);
    #[cfg(not(target_arch = "wasm32"))]
    if panel.action == PANEL_WRITE {
        let to = destination(_catalog, &panel.target.1)
            .or_else(|| _catalog.machines.iter().find(|m| m.id == panel.target.0).map(|m| m.name.clone()))
            .unwrap_or_else(|| panel.target.0.clone());
        let earlier = EarlierPanel { job: panel, to };
        set_field(app, EARLIER_PANEL, Some(earlier.running_state()));
        app.left_cut_panel = Some(earlier);
    }
}

/// Shows the end of an earlier cutter operation. A send canceled before any of its job went out
/// has nothing to add to the status line.
fn show_left(app: &mut VectorcraftApp) {
    #[cfg(not(target_arch = "wasm32"))]
    show_left_panel(app);
    let Some(sending) = &app.left_cut_send else { return };
    let Some(result) = ended(sending) else { return };
    let canceled_before_sending =
        matches!(&result, Err(SendFailure::Send(SendError::Canceled))) && sending.control.end() == vectorcraft_cut::send::JobEnd::NotNeeded;
    let text = (!canceled_before_sending).then(|| ended_text(&ended_state(sending, result)));
    app.left_cut_send = None;
    if let Some(text) = text {
        app.status(text);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn show_left_panel(app: &mut VectorcraftApp) {
    let Some(panel) = &app.left_cut_panel else { return };
    let Some(result) = panel_result(&panel.job) else { return };
    let mut state = match result {
        Ok(PanelDone::Wrote(receipt)) => panel_written(receipt),
        Ok(PanelDone::Read(_)) => return,
        Err(message) => json!({"ok": false, "action": PANEL_WRITE, "message": message}),
    };
    state["to"] = json!(panel.to);
    app.left_cut_panel = None;
    if is_open(app) {
        set_field(app, EARLIER_PANEL, Some(FieldValue::Json(state)));
    } else {
        app.status(panel_result_text(&state));
    }
}

/// The result of `sending`, once it has ended. It is given out once.
fn ended(sending: &Sending) -> Option<Result<Sent, SendFailure>> {
    match sending.done.try_recv() {
        Ok(result) => Some(result.map_err(SendFailure::Send)),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Err(SendFailure::WorkerStopped)),
    }
}

/// Whether Cut is open.
pub(crate) fn is_open(app: &VectorcraftApp) -> bool {
    app.cut_dialog.is_some() && app.dialogs().is_some_and(|d| d.with(|h| h.get_by_id::<HostedParamDialog>(dialog_id(KIND)).is_some()))
}

/// A row of choices over `(id, label)` pairs whose labels are translated.
fn choices(key: &str, label: &'static str, rows: impl IntoIterator<Item = (String, String)>) -> Param {
    let options = rows.into_iter().map(|(id, name)| (id, Label::from(tl!(name.as_str()).to_string()))).collect();
    Param::new(key, label, ParamKind::choice(options, None))
}

/// A number row from `min` to `max`.
fn number(key: &str, label: &'static str, default: f64, (min, max): (f64, f64), decimals: u32) -> Param {
    Param::number(key, label, default, 1.0, decimals).bounds(Some(min), Some(max))
}

/// A whole-number row that a check box switches on: unset, the key is left out.
fn optional(key: &str, label: &'static str, (min, max): (f64, f64), initial: f64, decimals: u32) -> Param {
    Param::new(key, label, ParamKind::optional_number(min, max, None, initial, decimals))
}

/// The rows, for the machine and language `fields` choose.
fn rows(catalog: &Arc<Catalog>, fields: &DialogFields) -> Vec<Param> {
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let language = catalog.language(&machine, fields).cloned().unwrap_or_default();
    let names = |ids: &[String], all: &[(String, String)]| -> Vec<(String, String)> {
        ids.iter().map(|id| (id.clone(), all.iter().find(|(a, _)| a == id).map_or_else(|| id.clone(), |(_, n)| n.clone()))).collect()
    };
    let languages: Vec<(String, String)> = catalog.languages.iter().map(|l| (l.id.clone(), l.name.clone())).collect();
    let speed = machine.speed.filter(|_| language.speed);
    let force = machine.force.filter(|_| language.force);
    let acceleration = machine.acceleration.filter(|_| language.acceleration);
    let conditions = machine.conditions.filter(|_| language.condition);
    let speed_label = if machine.conditions.is_some() { tl!("Speed (cm/s):") } else { tl!("Speed:") };
    let depth = catalog.depth(&machine, &language, fields);
    let pen = catalog.pen(fields);
    let shown_preview = Arc::clone(catalog);
    let mut rows = vec![
        Param::new(
            "machine",
            tl!("Machine:"),
            ParamKind::choice(catalog.machines.iter().map(|m| (m.id.clone(), Label::from(m.name.clone()))).collect(), Some(FIRST_USE.to_string())),
        ),
        choices("language", tl!("Language:"), names(&machine.languages, &languages)),
        choices("tool", tl!("Tool:"), names(&machine.tools, &catalog.tools)),
        optional("toolCondition", tl!("Tool Condition:"), (1.0, conditions.unwrap_or(8.0)), 1.0, 0).shown(conditions.is_some()),
        optional("toolSpeed", speed_label, speed.unwrap_or((1.0, 255.0)), speed.map_or(1.0, |r| r.0), 0).shown(speed.is_some()),
        optional("toolForce", tl!("Force:"), force.unwrap_or((1.0, 255.0)), force.map_or(1.0, |r| r.0), 0).shown(force.is_some()),
        optional("toolAcceleration", tl!("Acceleration:"), acceleration.unwrap_or((1.0, 255.0)), acceleration.map_or(1.0, |r| r.0), 0)
            .shown(acceleration.is_some()),
        optional("bladeOffset", tl!("Blade Offset (mm):"), (0.0, 2.0), 0.9, 2).shown(language.blade_offset && !pen),
        optional("toolDepth", tl!("Blade Depth:"), depth.unwrap_or((1.0, 10.0)), depth.map_or(1.0, |r| r.0), 0).shown(depth.is_some()),
        Param::new("passes", tl!("Passes:"), ParamKind::int(Some(1), Some(10), 1)).beside_next(),
        number("overcut", tl!("Overcut (mm):"), 0.0, (0.0, 2.0), 2),
        Param::section(tl!("Layout")),
        choice_param("origin", tl!("Place By:"), [("corner", "Top-Left Corner"), ("center", "Center")]),
        number("positionX", tl!("X (mm):"), 0.0, (-100_000.0, 100_000.0), 2).beside_next(),
        number("positionY", tl!("Y (mm):"), 0.0, (-100_000.0, 100_000.0), 2).tooltip(if language.id == "hpgl" {
            tl!("Y places the cut down from the media's top edge. HP-GL writes Y up from the media's bottom edge when Media Length is set, else from the cut's bottom edge, so without Media Length Y does not move the cut in the file.")
        } else if language.id.starts_with("camm") {
            tl!("Y places the cut down from the media's top edge. CAMM-GL III writes Y up from the cut's bottom edge, so Y does not move the cut in the file: the cut starts at the origin set on the machine.")
        } else {
            tl!("Distance from the media's top edge.")
        }),
        number("scale", tl!("Scale (%):"), 100.0, (1.0, 10_000.0), 1),
        Param::new("rotation", tl!("Rotation:"), ParamKind::angle_in(-360.0, 360.0, 0.0, 1)),
        check_param("mirrorHorizontal", tl!("Mirror Horizontally")),
        check_param("mirrorVertical", tl!("Mirror Vertically")),
        Param::new("copies", tl!("Copies:"), ParamKind::int(Some(1), Some(1000), 1)),
        optional("columns", tl!("Copies per Row:"), (1.0, 1000.0), 2.0, 0),
        number("spacing", tl!("Spacing (mm):"), 5.0, (0.0, 10_000.0), 2),
        Param::section(tl!("Media")),
        optional("mediaWidth", tl!("Media Width (mm):"), (1.0, 100_000.0), machine.media_width.unwrap_or(300.0), 1),
        optional("mediaLength", tl!("Media Length (mm):"), (1.0, 100_000.0), 1000.0, 1),
    ];
    rows.extend(connection_rows(catalog, fields));
    rows.extend(panel_rows(&machine));
    rows.push(
        Param::custom("preview", tl!("Preview:"), move |ui, fields, cx| preview_ui(ui, fields, cx, &shown_preview))
            .companions([PREVIEW, ERROR, TRANSCRIPT, PATH, SENDING, SENT, EARLIER, CHANGED, EARLIER_PANEL])
            .on_set(set_shown)
            .full_width(),
    );
    rows
}

/// What `ui.dialog.set` may give the rows that show a job: the file to export to. The rest tells what
/// the app did, and is refused.
fn set_shown(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    use craft::ui::dialog::FieldRefusal;
    let path = value.as_str().filter(|_| key == PATH).ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?;
    fields.set(key, FieldValue::Text(path.to_string()));
    Ok(())
}

/// The rows that say where Send sends the job, each shown for its kind of connection.
#[cfg(not(target_arch = "wasm32"))]
fn connection_rows(catalog: &Catalog, fields: &DialogFields) -> Vec<Param> {
    let kind = connection_kind(fields);
    let serial = kind == "serial";
    let mut cutters = vec![(FIRST_CUTTER.to_string(), Label::from(tl!("Cutter for This Machine").to_string()))];
    cutters.extend(catalog.usb.iter().map(|cutter| (cutter.at.clone(), Label::from(cutter.name.clone()))));
    if fields.text("usbDevice") == Some(MISSING_CUTTER) {
        cutters.push((MISSING_CUTTER.to_string(), Label::from(tl!("Cutter used last (not connected)").to_string())));
    }
    // `choice_param` translates these.
    let usb = if vectorcraft_cut::device::USB { tl_later!("USB") } else { tl_later!("USB (unavailable)") };
    let kinds = [("usb", usb), ("serial", tl_later!("Serial Port")), ("network", tl_later!("Network")), ("file", tl_later!("File or Device"))];
    let mut connection = choice_param(
        "connection",
        tl!("Connection:"),
        kinds.into_iter().filter(|(id, _)| vectorcraft_cut::device::USB || kind == "usb" || *id != "usb"),
    );
    let mut serial_port = Param::new("serialPort", tl!("Serial Port:"), ParamKind::text(catalog.serial.clone().unwrap_or_default())).shown(serial);
    if catalog.flatpak {
        connection = connection.disabled_option("serial", tl!(SERIAL_IN_FLATPAK));
        serial_port = serial_port.disabled().tooltip(tl!(SERIAL_IN_FLATPAK));
    }
    let network = if kind == "network" { network_text(catalog.machine(fields)) } else { None };
    vec![
        Param::section(tl!("Connection")),
        connection,
        Param::new("usbDevice", tl!("Cutter:"), ParamKind::choice(cutters, Some(FIRST_CUTTER.to_string())))
            .shown(kind == "usb" && vectorcraft_cut::device::USB),
        serial_port,
        Param::new("baud", tl!("Speed (bits per second):"), ParamKind::int(Some(300), Some(921_600), DEFAULT_BAUD))
            .shown(serial && !catalog.flatpak),
        choice_param(
            "flow",
            tl!("Flow Control:"),
            [("none", tl_later!("None")), ("software", tl_later!("Software (XON/XOFF)")), ("hardware", tl_later!("Hardware (RTS/CTS)"))],
        )
        .tooltip(tl!("How the plotter holds back data while its buffer is full. Choose what the plotter is set to. With None, a plotter with a small buffer can lose a part of the job."))
        .shown(serial && !catalog.flatpak),
        Param::new("address", tl!("Address:"), ParamKind::text(""))
            .tooltip(tl!("Give the plotter a fixed address, so that it stays the same. A box that puts a serial port on the network often takes jobs on port 4001, 10001 or 2101: type the port after the address, as host:port, and turn on flow control in the box."))
            .shown(kind == "network"),
        Param::read_only_text("networkNote", "", network.clone().unwrap_or_default()).full_width().shown(network.is_some()),
        Param::new("devicePath", tl!("File or Device:"), ParamKind::text("")).shown(kind == "file"),
    ]
}

/// What the dialog says about the network port of `machine`, when one is documented.
#[cfg(not(target_arch = "wasm32"))]
fn network_text(machine: Option<&MachineRow>) -> Option<String> {
    use vectorcraft_cut::Network;
    let machine = machine?;
    let port = match machine.network? {
        Network::Raw => tl!("This machine takes jobs on port 9100."),
        Network::Ethernet => {
            tl!("This machine has a network port. If its manual or its panel gives a port number, type it after the address, as host:port.")
        }
    };
    Some(if machine.network_notes.is_empty() { port.to_string() } else { format!("{port} {}", tl!(machine.network_notes.as_str())) })
}

/// The kind of connection `fields` choose. When they choose none, it is `usb`, or `serial` in a build
/// without USB support ([`vectorcraft_cut::device::USB`]).
#[cfg(not(target_arch = "wasm32"))]
fn connection_kind(fields: &DialogFields) -> &str {
    fields.text("connection").unwrap_or(if vectorcraft_cut::device::USB { "usb" } else { "serial" })
}

/// The web build sends nothing, so it has no Connection rows.
#[cfg(target_arch = "wasm32")]
fn connection_rows(_: &Catalog, _: &DialogFields) -> Vec<Param> {
    Vec::new()
}

/// The Cutter Panel rows, shown for a GCC machine: the panel settings to write, each unset or
/// [`KEEP`] by default, and the buttons that read and write them.
#[cfg(not(target_arch = "wasm32"))]
fn panel_rows(machine: &MachineRow) -> Vec<Param> {
    use vectorcraft_cut::gcc::{BladeOffset, Series};
    let series = Series::of_id(&machine.id);
    let gcc = series.is_some();
    let forces = series.map_or(1..=1, Series::force_g);
    let forces = (f64::from(*forces.start()), f64::from(*forces.end()));
    let mut offsets = vec![(KEEP.to_string(), Label::from(tl!("Leave As Set").to_string()))];
    offsets.extend(BladeOffset::ALL.iter().map(|o| {
        let mm = shown(&json!(f64::from(o.um()) / 1000.0), 3);
        (o.um().to_string(), Label::from(crate::i18n::fmt(tl!("{mm} mm"), &[("mm", &mm)])))
    }));
    let place = tl!("The setting's place in the cutter's panel list, from 0.");
    vec![
        Param::section(tl!("Cutter Panel")).shown(gcc),
        Param::new("panelBladeOffset", tl!("Blade Offset:"), ParamKind::choice(offsets, Some(KEEP.to_string()))).shown(gcc),
        optional("panelForce", tl!("Force (g):"), forces, forces.0, 0).shown(gcc),
        optional("panelQuality", tl!("Vector Quality:"), (0.0, 255.0), 0.0, 0).tooltip(place).shown(gcc),
        optional("panelSmoothing", tl!("Smoothing:"), (0.0, 255.0), 0.0, 0).tooltip(place).shown(gcc),
        optional("panelAutoUnroll", tl!("Auto Unroll:"), (0.0, 255.0), 0.0, 0).tooltip(place).shown(gcc),
        Param::custom("panel", tl!("Panel:"), panel_ui).companions([PANEL]).on_set(set_shown).full_width().shown(gcc),
    ]
}

/// The web build reaches no cutter, so it has no Cutter Panel rows.
#[cfg(target_arch = "wasm32")]
fn panel_rows(_: &MachineRow) -> Vec<Param> {
    Vec::new()
}

/// The panel row: Read Panel Settings and Write Panel Settings, then the request that runs or how
/// the last one ended. The buttons wait while a request runs.
#[cfg(not(target_arch = "wasm32"))]
fn panel_ui(ui: &mut egui::Ui, fields: &mut DialogFields, cx: &mut CustomContext) -> egui::Response {
    let state = match fields.get(PANEL) {
        Some(FieldValue::Json(v)) => v.clone(),
        _ => Value::Null,
    };
    let running = state["running"].as_str();
    let earlier_write_runs = matches!(fields.get(EARLIER_PANEL), Some(FieldValue::Json(earlier)) if earlier["running"] == PANEL_WRITE);
    let ready = running.is_none() && !earlier_write_runs;
    let mut pressed = None;
    let shown = Stack::new().show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            if Button::new(tl!("Read Panel Settings")).enabled(ready).show(ui).clicks > 0 {
                pressed = Some(PANEL_READ);
            }
            if Button::new(tl!("Write Panel Settings")).enabled(ready).show(ui).clicks > 0 {
                pressed = Some(PANEL_WRITE);
            }
        });
        if let Some(action) = running {
            let doing = if action == PANEL_WRITE { tl!("Writing the panel settings…") } else { tl!("Reading the panel settings…") };
            Text::new(doing).show(ui);
            if action == PANEL_WRITE && Button::new(tl!("Stop Waiting")).show(ui).clicks > 0 {
                pressed = Some(PANEL_STOP);
            }
        } else {
            panel_result_ui(ui, &state);
        }
    });
    if let Some(action) = pressed {
        cx.request_action(action);
    }
    shown.output
}

#[cfg(not(target_arch = "wasm32"))]
fn earlier_panel_ui(ui: &mut egui::Ui, state: &Value) -> bool {
    if state["running"] == PANEL_WRITE {
        let to = state["to"].as_str().unwrap_or_default();
        let text = crate::i18n::fmt(tl!("Writing the panel settings to {destination}…"), &[("destination", to)]);
        Notice::new(Tone::Info, text).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        return Button::new(tl!("Stop Waiting")).show(ui).clicks > 0;
    }
    panel_result_ui(ui, state);
    false
}

#[cfg(not(target_arch = "wasm32"))]
fn panel_result_ui(ui: &mut egui::Ui, state: &Value) {
    if state["ok"].as_bool() == Some(true) {
        let tone = if state["confirmed"] == false { Tone::Info } else { Tone::Good };
        Notice::new(tone, panel_result_text(state)).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        for unread in state["unread"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), unread)).layout(NoticeLayout::Inline).show(ui);
        }
    } else if state["message"].is_string() {
        Notice::new(Tone::Bad, panel_result_text(state)).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn panel_result_text(state: &Value) -> String {
    let message = if let Some(error) = state["message"].as_str() { crate::i18n::message(crate::i18n::current(), error) } else { panel_text(state) };
    if let Some(to) = state["to"].as_str() {
        crate::i18n::fmt(tl!("{destination}: {message}"), &[("destination", to), ("message", &message)])
    } else {
        message
    }
}

/// What a panel request that ended well (`s`, the `__panel` field) reports.
#[cfg(not(target_arch = "wasm32"))]
fn panel_text(s: &Value) -> String {
    if s["action"] == PANEL_WRITE {
        if s["confirmed"] == false {
            return tl!("The settings were sent. The plotter has not confirmed them.").to_string();
        }
        return tl!("Wrote the panel settings to the cutter.").to_string();
    }
    let mut text = match s["model"].as_str() {
        Some(model) => crate::i18n::fmt(tl!("Read the panel settings of the {model}."), &[("model", model)]),
        None => tl!("Read the panel settings.").to_string(),
    };
    if let Some([w, l]) = s["media"].as_array().map(Vec::as_slice).and_then(|m| <&[Value; 2]>::try_from(m).ok()) {
        text.push(' ');
        text.push_str(&crate::i18n::fmt(tl!("Media loaded: {width} × {length} mm."), &[("width", &shown(w, 1)), ("length", &shown(l, 1))]));
    }
    text
}

/// Where `fields` send the job: over USB with no cutter chosen, to the cutter of the machine the job
/// is written for. An error names a value that is missing or out of range.
#[cfg(not(target_arch = "wasm32"))]
fn connection(catalog: &Catalog, fields: &DialogFields) -> Result<vectorcraft_cut::device::Connection, String> {
    use vectorcraft_cut::device::{BAUDS, Connection, Flow};
    let text = |key: &str| fields.text(key).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    match connection_kind(fields) {
        // A saved choice of USB, in a build without it, until another connection is chosen.
        "usb" if !vectorcraft_cut::device::USB => Err("USB cutters are not available on this system: choose another connection".to_string()),
        "usb" if fields.text("usbDevice") == Some(MISSING_CUTTER) => Err(CUTTER_IS_MISSING.to_string()),
        "usb" => Ok(Connection::Usb {
            location: text("usbDevice").filter(|at| at != FIRST_CUTTER),
            machine: catalog.machine(fields).map(|m| m.id.clone()),
        }),
        // A connection saved by an app that was not in a Flatpak.
        "serial" if catalog.flatpak => Err(SERIAL_IN_FLATPAK.to_string()),
        "serial" => {
            let path = text("serialPort").ok_or("enter the serial port the cutter is on")?;
            // The defaults are for settings saved without the value. One of another type is refused.
            let baud = if fields.contains("baud") { fields.int("baud") } else { Some(DEFAULT_BAUD) };
            let baud = baud
                .and_then(|b| u32::try_from(b).ok())
                .filter(|b| BAUDS.contains(b))
                .ok_or("the serial speed must be from 300 to 921,600 bits per second")?;
            let flow = if fields.contains("flow") {
                let id = fields.text("flow").unwrap_or_default();
                Flow::from_id(id).ok_or_else(|| format!("unknown flow control {id:?}"))?
            } else {
                Flow::default()
            };
            Ok(Connection::Serial { path, baud, flow })
        }
        "network" => Ok(Connection::Network { address: text("address").ok_or("enter the cutter's network address")? }),
        // A file name may start or end with spaces: only a blank one is refused.
        "file" => {
            let path = fields.text("devicePath").filter(|p| !p.trim().is_empty()).ok_or("enter the file or device to send the job to")?;
            Ok(Connection::File { path: path.into() })
        }
        other => Err(format!("unknown connection {other:?}")),
    }
}

/// The name of the cutter `connection` leads to, as the progress and the result of a send show it: its
/// address, its port, or the USB device chosen. `None` for the cutter of the machine and for a file.
#[cfg(not(target_arch = "wasm32"))]
fn destination(catalog: &Catalog, connection: &vectorcraft_cut::device::Connection) -> Option<String> {
    use vectorcraft_cut::device::Connection;
    match connection {
        Connection::Network { address } => Some(address.clone()),
        Connection::Serial { path, .. } => Some(path.clone()),
        Connection::Usb { location: Some(at), .. } => Some(catalog.usb_at(at).map_or(at, |cutter| &cutter.name).clone()),
        Connection::Usb { location: None, .. } | Connection::File { .. } => None,
    }
}

/// The params of `cut.preview`, `cut.dryRun` and `cut.export` for `fields`: a tool setting the
/// machine's language does not set is left out.
fn params(catalog: &Catalog, fields: &DialogFields) -> Value {
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let language = catalog.language(&machine, fields).cloned().unwrap_or_default();
    let tool = chosen_tool(&machine, fields);
    let depth = catalog.depth(&machine, &language, fields);
    let mut p = Map::new();
    p.insert("machine".into(), json!(machine.id));
    // A machine with no language: `cut.preview` refuses the job and says why.
    if !language.id.is_empty() {
        p.insert("language".into(), json!(language.id));
    }
    if let Some(tool) = tool {
        p.insert("tool".into(), json!(tool));
    }
    // Send fractions as entered so the cut command can report that the setting needs a whole number.
    let whole = |k: &str| fields.number(k).map(|n| if n.fract() == 0.0 { json!(n as i64) } else { json!(n) });
    let shown = [
        ("toolCondition", language.condition && machine.conditions.is_some()),
        ("toolSpeed", language.speed && machine.speed.is_some()),
        ("toolForce", language.force && machine.force.is_some()),
        ("toolAcceleration", language.acceleration && machine.acceleration.is_some()),
        ("toolDepth", depth.is_some()),
        ("columns", true),
    ];
    for (key, on) in shown {
        if let Some(v) = whole(key).filter(|_| on) {
            p.insert(key.into(), v);
        }
    }
    if language.blade_offset
        && tool != Some("pen")
        && let Some(v) = fields.number("bladeOffset")
    {
        p.insert("bladeOffset".into(), json!(v));
    }
    p.insert("passes".into(), json!(fields.int("passes").unwrap_or(1)));
    p.insert("copies".into(), json!(fields.int("copies").unwrap_or(1)));
    for (key, default) in [("overcut", 0.0), ("spacing", 5.0), ("rotation", 0.0)] {
        p.insert(key.into(), json!(fields.number(key).unwrap_or(default)));
    }
    p.insert("origin".into(), json!(fields.text("origin").unwrap_or("corner")));
    p.insert("position".into(), json!([fields.number("positionX").unwrap_or(0.0), fields.number("positionY").unwrap_or(0.0)]));
    p.insert("scale".into(), json!(fields.number("scale").unwrap_or(100.0) / 100.0));
    for key in ["mirrorHorizontal", "mirrorVertical"] {
        p.insert(key.into(), json!(fields.bool(key).unwrap_or(false)));
    }
    for key in ["mediaWidth", "mediaLength"] {
        if let Some(v) = fields.number(key) {
            p.insert(key.into(), json!(v));
        }
    }
    Value::Object(p)
}

/// The saved settings, with each machine's own settings under `presets`. Settings saved with one
/// connection for all machines have it beside `machine`: it goes to that machine, unless the machine
/// has a connection of its own, and to no other.
fn saved_settings(app: &VectorcraftApp) -> Map<String, Value> {
    let mut saved = app.ui.cut.as_object().cloned().unwrap_or_default();
    let shared: Map<String, Value> = CONNECTION_KEYS.into_iter().filter_map(|key| saved.remove_entry(key)).collect();
    let Some(machine) = saved.get("machine").and_then(Value::as_str).filter(|_| !shared.is_empty()).map(str::to_string) else {
        return saved;
    };
    let mut presets = saved.get("presets").and_then(Value::as_object).cloned().unwrap_or_default();
    let mut own = presets.get(&machine).and_then(Value::as_object).cloned().unwrap_or_default();
    if !CONNECTION_KEYS.iter().any(|key| own.contains_key(*key)) {
        own.extend(shared);
    }
    presets.insert(machine, Value::Object(own));
    saved.insert("presets".into(), Value::Object(presets));
    saved
}

/// The fields Cut opens with: the last settings, over the settings of their machine.
fn opening(app: &VectorcraftApp, catalog: &Arc<Catalog>) -> DialogFields {
    let saved = saved_settings(app);
    let machine =
        saved.get("machine").and_then(Value::as_str).filter(|id| catalog.machines.iter().any(|m| m.id == *id)).unwrap_or(FIRST_USE).to_string();
    let machine = machine.as_str();
    let mut json: Map<String, Value> = saved.into_iter().filter(|(k, _)| k != "presets" && !machine_keys().any(|own| own == k)).collect();
    json.insert("machine".into(), json!(machine));
    json.extend(preset(app, catalog, machine));
    let probe = DialogFields::from_pairs([("machine", machine)]);
    form::fields_of(&rows(catalog, &probe), &json)
}

/// The tool settings and connection remembered for `machine`, with its first language and tool and the
/// default connection where none are. A remembered USB cutter is taken only when it is listed
/// ([`Catalog::remembered_usb`]). When one with a serial number is not, the choice is [`MISSING_CUTTER`], so
/// that the job does not go to another one unasked.
fn preset(app: &VectorcraftApp, catalog: &Catalog, machine: &str) -> Map<String, Value> {
    let saved = saved_settings(app);
    let mut out = saved.get("presets").and_then(|p| p[machine].as_object()).cloned().unwrap_or_default();
    #[cfg(not(target_arch = "wasm32"))]
    match catalog.remembered_usb(&out).map(|at| json!(at)) {
        Some(at) => out.insert("usbDevice".into(), at),
        None if out.contains_key(USB_SERIAL) => out.insert("usbDevice".into(), json!(MISSING_CUTTER)),
        None => out.remove("usbDevice"),
    };
    out.retain(|k, _| machine_keys().any(|own| own == k));
    if let Some(m) = catalog.machines.iter().find(|m| m.id == machine) {
        for (key, first) in [("language", m.languages.first()), ("tool", m.tools.first())] {
            if let Some(first) = first {
                out.entry(key).or_insert_with(|| json!(first));
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    for (key, default) in [
        ("connection", json!(connection_kind(&DialogFields::new()))),
        ("usbDevice", json!(FIRST_CUTTER)),
        ("serialPort", json!(catalog.serial.as_deref().unwrap_or_default())),
        ("baud", json!(DEFAULT_BAUD)),
        ("flow", json!(vectorcraft_cut::device::Flow::default().id())),
        ("address", json!("")),
        ("devicePath", json!("")),
    ] {
        out.entry(key).or_insert(default);
    }
    out.entry("passes").or_insert(json!(1));
    out.entry("overcut").or_insert(json!(0.0));
    out
}

/// Open Cut for the selected paths.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document".into());
    }
    // Keep an open dialog's progress and result while a send or panel request is running.
    if is_open(app) {
        if app.cut_dialog.as_ref().is_some_and(|o| o.sending.is_some() || o.panel.is_some()) {
            return Ok(Value::Null);
        }
    } else if let Some(closed) = app.cut_dialog.take() {
        close_open(app, closed);
    }
    let reply = app.session.execute("cut.machines", &json!({})).map_err(|e| e.to_string())?;
    let catalog = Catalog::read(&reply);
    #[cfg(not(target_arch = "wasm32"))]
    let catalog = catalog.with_ports();
    let catalog = Arc::new(catalog);
    let mut fields = opening(app, &catalog);
    if let Some(panel) = &app.left_cut_panel {
        fields.set(EARLIER_PANEL, panel.running_state());
    }
    // The machine whose tool settings the fields opened with: choosing another before the first
    // frame still loads that machine's settings.
    let machine = catalog.machine(&fields).map(|m| m.id.clone());
    let tools = tools_of(&fields);
    let panel_target = panel_target(&fields);
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let rows_catalog = Arc::clone(&catalog);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        let (_, send) = send_button(fields);
        ParamDialog::new(KIND, crate::i18n::tr_ctx(crate::i18n::current(), "cutting", "Cut"), rows(&rows_catalog, fields))
            .values(Bind::bound(fields))
            .ok_label(tl!("Export Cut File").into())
            .extra_buttons(vec![(DRY_RUN.into(), FooterButton::new(tl!("Dry Run"), DialogRole::Other).stays_open(true)), (SEND.into(), send)])
    });
    let ok_catalog = Arc::clone(&catalog);
    if open_held(app, dialog, move |app, result: &ParamResult| confirm(app, &ok_catalog, &result.fields)).is_none() {
        return Err("no window".into());
    }
    let target = panel_target.clone();
    app.cut_dialog = Some(Open {
        catalog,
        shown: None,
        transcript: None,
        machine,
        tools,
        sending: None,
        panel: None,
        panel_target,
        target,
        set_by_automation: false,
    });
    Ok(Value::Null)
}

/// Send, Cancel Send while a part of the job is left to send, or Stop Waiting while the cutter takes
/// the end.
fn send_button(fields: &DialogFields) -> (&'static str, FooterButton) {
    if cfg!(target_arch = "wasm32") {
        return (
            SEND,
            FooterButton::new(tl!("Send"), DialogRole::Other)
                .enabled(false)
                .disabled_reason(tl!("Sending to a cutter needs the desktop app: export the cut file instead."))
                .stays_open(true),
        );
    }
    let Some(FieldValue::Json(sending)) = fields.get(SENDING) else {
        return (SEND, FooterButton::new(tl!("Send"), DialogRole::Other).stays_open(true));
    };
    let stage = sending["stage"].as_str().unwrap_or_default();
    let (action, label) = if [CONFIRMING, STOPPING].contains(&stage) { (STOP_SEND, tl!("Stop Waiting")) } else { (CANCEL_SEND, tl!("Cancel Send")) };
    (action, FooterButton::new(label, DialogRole::Other).stays_open(true).enabled(stage != CLOSING).disabled_reason(tl!("Closing the connection…")))
}

/// Where the context keeps the action that the Send button showed when the pointer was pressed.
fn press_key() -> egui::Id {
    egui::Id::unique("cut.send.pressed-on")
}

/// Keeps the `action` that the Send button shows when the pointer is pressed, until the pointer is up
/// again.
fn note_press(ctx: &egui::Context, action: &'static str) {
    let (pressed, held) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.any_down() || i.pointer.any_released()));
    if pressed {
        ctx.data_mut(|d| d.insert_temp(press_key(), Some(action)));
    } else if !held {
        ctx.data_mut(|d| d.insert_temp(press_key(), None::<&'static str>));
    }
}

/// Whether the pointer was pressed while the Send button showed another action than `action`. Its
/// release does not count as a click then. A key press has no such start.
fn pressed_on_other(ctx: &egui::Context, action: &str) -> bool {
    ctx.data(|d| d.get_temp::<Option<&'static str>>(press_key())).flatten().is_some_and(|on| on != action)
}

/// Remembers the settings of `fields`: the machine and layout, and the tool settings and connection
/// under the machine. While automation acts, the connection saved for the machine and the machine that
/// Cut opens with stay as they were, so that a script does not choose where the person's next job goes.
fn remember(app: &mut VectorcraftApp, catalog: &Arc<Catalog>, fields: &DialogFields) {
    let mut json = form::json_of(&rows(catalog, fields), fields);
    for key in [PATH, SENDING, SENT, EARLIER, CHANGED, PANEL, EARLIER_PANEL].into_iter().chain(PANEL_KEYS) {
        json.remove(key);
    }
    let Some(machine) = json.get("machine").and_then(Value::as_str).map(str::to_string) else { return };
    let saved = saved_settings(app);
    let mut presets = saved.get("presets").and_then(Value::as_object).cloned().unwrap_or_default();
    let (mut own, mut out): (Map<String, Value>, Map<String, Value>) = json.into_iter().partition(|(k, _)| machine_keys().any(|own| own == k));
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(cutter) = own.get("usbDevice").and_then(Value::as_str).and_then(|at| catalog.usb_at(at)) {
        own.insert(USB_NAME.into(), json!(cutter.name));
        if let Some(serial) = &cutter.serial {
            own.insert(USB_SERIAL.into(), json!(serial));
            // A second cutter may just have been unplugged since this serial was last saved.
            let was_shared = presets
                .get(&machine)
                .is_some_and(|before| before[USB_SERIAL].as_str() == Some(serial.as_str()) && before[USB_SERIAL_SHARED].as_bool() == Some(true));
            if was_shared || catalog.usb.iter().filter(|other| other.serial.as_ref() == Some(serial)).count() > 1 {
                own.insert(USB_SERIAL_SHARED.into(), json!(true));
            }
        }
    } else if own.get("usbDevice").and_then(Value::as_str) == Some(MISSING_CUTTER) {
        // The cutter that is not connected stays the remembered one.
        for key in ["usbDevice", USB_NAME, USB_SERIAL, USB_SERIAL_SHARED] {
            own.remove(key);
            if let Some(before) = presets.get(&machine).and_then(|p| p.get(key)) {
                own.insert(key.into(), before.clone());
            }
        }
    }
    if app.automation_is_acting() {
        match saved.get("machine") {
            Some(before) => out.insert("machine".into(), before.clone()),
            None => out.remove("machine"),
        };
        for key in CONNECTION_KEYS.into_iter().chain([USB_NAME, USB_SERIAL, USB_SERIAL_SHARED]) {
            own.remove(key);
            if let Some(before) = presets.get(&machine).and_then(|p| p.get(key)) {
                own.insert(key.into(), before.clone());
            }
        }
    }
    presets.insert(machine, Value::Object(own));
    out.insert("presets".into(), Value::Object(presets));
    app.ui.cut = Value::Object(out);
}

/// OK: encodes the program with `cut.export`, remembers the settings and writes the program to a
/// file asked for in a save panel (the web downloads it). A refused setting keeps the dialog open, and
/// so does OK while a send or panel request runs.
/// A machine chosen in the same request as OK has its tool settings loaded first ([`sync_machine`]).
/// The file the document was read from, when reading it left things out, is refused when typed in
/// Path, and asked about first when picked in the save panel.
fn confirm(app: &mut VectorcraftApp, catalog: &Arc<Catalog>, fields: &DialogFields) -> Result<(), String> {
    #[cfg(not(target_arch = "wasm32"))]
    let pressed = fields;
    require_canceled_worker_finished(app)?;
    // OK closes the dialog, canceling any pending operation and dropping its result.
    if app.cut_dialog.as_ref().is_some_and(|o| o.sending.is_some()) {
        return Err(EXPORT_WHILE_SENDING.into());
    }
    if app.cut_dialog.as_ref().is_some_and(|o| o.panel.is_some()) {
        return Err(tl!("Wait for the cutter panel request to finish before exporting a cut file.").into());
    }
    let mut fields = synced(app, fields.clone()).0;
    // The answer is taken before the frame's pump loads a machine chosen in the same request: the
    // dialog, which the pump has brought up to date, holds that machine's settings.
    if let Some(live) = fields_of(app).filter(|live| live.text("machine") == fields.text("machine")) {
        for key in machine_keys() {
            match live.get(key) {
                Some(v) => fields.set(key, v.clone()),
                None => {
                    fields.remove(key);
                }
            }
        }
    }
    let fields = &fields;
    #[cfg(not(target_arch = "wasm32"))]
    let (earlier, statuses) = (unseen_panel_result(app, pressed), app.ui.status_sets);
    let mut p = params(catalog, fields);
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let ext = machine.file_extension.as_deref().or_else(|| catalog.language(&machine, fields).map(|l| l.extension.as_str())).unwrap_or("plt");
    if let Some(path) = fields.text(PATH).filter(|p| !p.is_empty()) {
        // `io::run_to_file` writes the bytes itself, so `cut.export` never sees the path: the file the
        // document was read from, when reading it left things out, is refused here as `cut.export` refuses it.
        if let Some(losses) = app.session.active().and_then(|st| fileio::overwrite_losses(st, path, &p)) {
            return Err(io::save::lossy_overwrite_error(path, losses));
        }
        p["path"] = json!(path);
        io::run_to_file(app, "cut.export", ext, p, exported)?;
    } else {
        // Encoded before the save panel opens, so a refused setting keeps the dialog open. The
        // document it was made from is the one whose source file is checked, and the bytes encoded
        // now are the ones written: the panel and the question can answer after another document,
        // or another selection, is active, or after that document has closed.
        let st = app.session.active().ok_or("no document")?;
        let source = fileio::lossy_source(st, &p);
        let at = app.session.journal.len();
        let mut reply = app.session.execute("cut.export", &p).map_err(|e| e.to_string())?;
        let source = source.map(|source| source.writing(io::export::written_format("cut.export", &reply)));
        // The cutter language comes from the job settings. The picked file's extension does not select it.
        let recorded = io::export::take_back_step(app, at, "cut.export", None);
        let bytes = io::export::take_output(&mut reply)?;
        io::save::made_file_path(app, ext, move |app, picked| {
            let write = |app: &mut VectorcraftApp, picked: String, (bytes, reply, recorded): (Vec<u8>, Value, Option<_>), source| {
                let write = move |app: &mut VectorcraftApp, path: &str| {
                    let step = io::export::written_step(app, recorded.as_ref(), path)?;
                    io::save::write_reporting(app, path, &bytes)?;
                    Ok(step)
                };
                io::save::write_asking_for_source(app, picked, source, write, move |app, path, step| {
                    let r = exported(app, path, reply);
                    // After the status: a recording whose steps no longer fit names its limit there.
                    if let Some(step) = step {
                        step.journal(app);
                    }
                    r
                })
            };
            let (later, path) = ((bytes.clone(), reply.clone(), recorded.clone()), picked.clone());
            let then: crate::dialogs::confirm::Then = Box::new(move |app| write(app, path, later, None));
            if let Some(asked) = io::save::ask_before_losing_then(app, source.as_ref(), &picked, then) {
                return Ok(asked);
            }
            write(app, picked, (bytes, reply, recorded), source)
        })?;
    }
    remember(app, catalog, fields);
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(earlier) = earlier {
        // The export's own status, such as the encoding's warnings, stays beside it.
        let status = if app.ui.status_sets == statuses { earlier } else { format!("{earlier} {}", app.ui.status) };
        app.status(status);
    }
    Ok(())
}

/// How an earlier panel write ended, when its result came after OK was pressed on `pressed`: the dialog
/// closes before it could show it.
#[cfg(not(target_arch = "wasm32"))]
fn unseen_panel_result(app: &VectorcraftApp, pressed: &DialogFields) -> Option<String> {
    let live = fields_of(app)?;
    match live.get(EARLIER_PANEL) {
        Some(FieldValue::Json(state)) if state["ok"].is_boolean() && pressed.get(EARLIER_PANEL) != live.get(EARLIER_PANEL) => {
            Some(panel_result_text(state))
        }
        _ => None,
    }
}

/// The reply of a cut file written to `path`: the encoding's warnings, which the preview did not
/// show, go to the status line.
fn exported(app: &mut VectorcraftApp, path: String, mut reply: Value) -> Result<Value, String> {
    let warnings: Vec<&str> = reply["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !warnings.is_empty() {
        app.status(warnings.join("; "));
    }
    reply["path"] = json!(path);
    Ok(reply)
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

/// Dry Run: shows the program the open dialog's settings write, as text, and remembers the settings.
pub(crate) fn dry_run(app: &mut VectorcraftApp) -> Result<Value, String> {
    let catalog = app.cut_dialog.as_ref().map(|o| Arc::clone(&o.catalog)).ok_or("Cut is not open")?;
    let fields = fields_of(app).ok_or("Cut is not open")?;
    // A machine chosen since the last frame: its tool settings are loaded before they are remembered under it.
    let fields = sync_machine(app, fields);
    let p = params(&catalog, &fields);
    let reply = app.session.execute("cut.dryRun", &p).map_err(|e| e.to_string())?;
    remember(app, &catalog, &fields);
    set_field(app, TRANSCRIPT, Some(FieldValue::Json(reply.clone())));
    let made = preview_key(app, &p);
    if let Some(open) = app.cut_dialog.as_mut() {
        open.transcript = made;
    }
    Ok(reply)
}

/// Send: starts sending the program `cut.export` would write to the connection the open dialog's
/// fields name, in the background, and remembers the settings. An error when a send already runs,
/// a value is missing, or the job is refused.
#[cfg(not(target_arch = "wasm32"))]
fn start_send(app: &mut VectorcraftApp) -> Result<(), String> {
    require_canceled_worker_finished(app)?;
    let catalog = app.cut_dialog.as_ref().map(|o| Arc::clone(&o.catalog)).ok_or("Cut is not open")?;
    if app.cut_dialog.as_ref().is_some_and(|o| o.sending.is_some()) {
        return Err("a job is being sent already".into());
    }
    if app.cut_dialog.as_ref().is_some_and(|o| o.panel.is_some()) {
        return Err(SEND_WHILE_PANEL.into());
    }
    let fields = fields_of(app).ok_or("Cut is not open")?;
    let connection = connection(&catalog, &fields)?;
    let p = params(&catalog, &fields);
    let file = match &connection {
        vectorcraft_cut::device::Connection::File { path } => Some(path.to_string_lossy().into_owned()),
        _ => None,
    };
    // Checked here, on the thread whose access is in force, before the send's own thread opens it.
    if let Some(file) = &file {
        vectorcraft_engine::file_access::check_write(file)?;
    }
    let made = app.session.with_layout_now(|s| vectorcraft_engine::cmd::cutjob::program(s, &p));
    let (plan, program) = made.map_err(|e| e.to_string())?;
    let source = file.as_ref().and_then(|_| fileio::lossy_source(app.session.doc().ok()?, &json!({})));
    // Only the path's text is compared here. The send's own thread finds the files, within the time limit of a write.
    if let (Some(source), Some(file)) = (&source, &file) {
        vectorcraft_engine::cmd::cutjob::check_send_name(source, file).map_err(|e| e.to_string())?;
    }
    let (before_registration_wait, _) = program.split_at_registration();
    if file.is_some() && !before_registration_wait.is_empty() {
        return Err(vectorcraft_cut::send::SendError::NoReplies.to_string());
    }
    let written_to = file.clone();
    let to = destination(&catalog, &connection);
    remember(app, &catalog, &fields);
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    let (tell, done) = mpsc::channel();
    let shared = Arc::clone(&control);
    let ctx = app.ui_ctx.clone();
    let language = plan.language;
    let thread = std::thread::Builder::new()
        .name("vectorcraft-cut-send".into())
        .spawn(move || {
            let sent = vectorcraft_cut::send::send(|| open_send_connection(&connection, source, language, &shared), language, &program, &shared);
            // The dialog may have closed, and the receiver with it.
            let _ = tell.send(sent);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        })
        .map_err(|e| e.to_string())?;
    if let Some(open) = app.cut_dialog.as_mut() {
        open.sending = Some(Sending { control, done, thread: Some(thread), warnings: plan.warnings, file: written_to, to });
    }
    set_field(app, SENT, None);
    show_sending(app);
    Ok(())
}

/// Checks the file destination against the document's files before the worker opens the connection. A folder that does
/// not answer within the time limit of a write fails the send.
#[cfg(not(target_arch = "wasm32"))]
fn open_send_connection(
    connection: &vectorcraft_cut::device::Connection,
    source: Option<fileio::LossySource>,
    language: vectorcraft_cut::Language,
    control: &vectorcraft_cut::send::Control,
) -> std::io::Result<Box<dyn vectorcraft_cut::send::Port + Send>> {
    if let (vectorcraft_cut::device::Connection::File { path }, Some(source)) = (connection, source) {
        let source = source.writing(Some(language.id()));
        let path = path.to_string_lossy().into_owned();
        vectorcraft_cut::device::within_write_timeout(move || {
            vectorcraft_engine::cmd::cutjob::check_send(&source, &path).map_err(|e| std::io::Error::other(e.to_string()))
        })?;
    }
    connection.open(control)
}

/// The web build reaches no cutter, so Send starts nothing.
#[cfg(target_arch = "wasm32")]
fn start_send(_: &mut VectorcraftApp) -> Result<(), String> {
    Ok(())
}

/// What a send is doing, as [`SENDING`] holds it. A send asked to stop is stopping, also before its
/// thread has seen it.
fn stage_of(control: &vectorcraft_cut::send::Control) -> &'static str {
    use vectorcraft_cut::send::Stage;
    match control.stage() {
        Stage::Confirming => CONFIRMING,
        Stage::Closing => CLOSING,
        Stage::Stopping => STOPPING,
        _ if control.canceled() => STOPPING,
        Stage::Opening => "opening",
        Stage::Waiting => "waiting",
        Stage::FindingMarks => "findingMarks",
        Stage::Sending => "sending",
    }
}

/// Send, Cancel Send or Stop Waiting: cancels the running send or ends its wait, or starts one and shows
/// why it could not start.
/// Only the person at the keyboard starts a send: a press that automation sent (a control or MCP
/// request, or injected input) is refused and starts nothing.
fn send_pressed(app: &mut VectorcraftApp, action: &str) {
    if let Some(sending) = app.cut_dialog.as_ref().and_then(|o| o.sending.as_ref()) {
        match action {
            CANCEL_SEND => sending.control.cancel(),
            STOP_SEND => sending.control.stop_waiting(),
            _ => {}
        }
        return;
    }
    if action != SEND {
        return;
    }
    if app.automation_is_acting() {
        app.status(SEND_BY_PERSON.to_string());
        set_field(app, SENT, Some(FieldValue::Json(json!({"ok": false, "message": SEND_BY_PERSON}))));
        return;
    }
    if let Err(message) = start_send(app) {
        set_field(app, SENT, Some(FieldValue::Json(json!({"ok": false, "message": message}))));
    }
}

/// Shows the running send's stage and progress in the open dialog, or its result once it has ended.
fn show_sending(app: &mut VectorcraftApp) {
    let Some(sending) = app.cut_dialog.as_mut().and_then(|o| o.sending.as_mut()) else { return };
    let Some(result) = ended(sending) else {
        let stage = stage_of(&sending.control);
        let (sent, total) = sending.control.progress();
        // A plotter may need some seconds for the end of a job. A file that takes nothing fails the send by itself.
        let waits = if stage == CONFIRMING { sending.control.waits_long() } else { sending.control.stalled() };
        let mut state = json!({"stage": stage, "sent": sent, "total": total, "stalled": waits && sending.file.is_none()});
        if let Some(to) = reached(sending) {
            state["to"] = json!(to);
        }
        set_field(app, SENDING, Some(FieldValue::Json(state)));
        return;
    };
    if let Some(thread) = sending.thread.take() {
        // The thread has sent its result, so it ends at once.
        let _ = thread.join();
    }
    let sent = ended_state(sending, result);
    if let Some(open) = app.cut_dialog.as_mut() {
        open.sending = None;
    }
    set_field(app, SENDING, None);
    set_field(app, SENT, Some(FieldValue::Json(sent)));
}

/// The cutter that `sending` goes to, with the network address it is connected to when a name was
/// given, or the address in another form.
fn reached(sending: &Sending) -> Option<String> {
    let to = sending.to.as_ref()?;
    let peer = sending.control.peer().map(|ip| ip.to_string()).filter(|ip| !to.contains(ip.as_str()));
    Some(peer.map_or_else(|| to.clone(), |ip| format!("{to} ({ip})")))
}

/// The `__sent` field of `sending`, which ended with `result`.
fn ended_state(sending: &Sending, result: Result<Sent, SendFailure>) -> Value {
    use vectorcraft_cut::send::JobEnd;
    // The bytes known to have gone out before a send failed: the write that failed may have taken more.
    let (done, total) = sending.control.progress();
    let mut state = match result {
        Ok(sent) => sent_state(sent),
        Err(error) => {
            let message = match error {
                SendFailure::Send(error) => error.to_string(),
                SendFailure::WorkerStopped => "sending stopped".to_string(),
            };
            json!({
                "ok": false, "message": message, "stage": stage_of(&sending.control), "sent": done, "total": total,
                "programWriteAttempted": sending.control.program_write_attempted(),
            })
        }
    };
    match sending.control.end() {
        JobEnd::NotNeeded => {}
        JobEnd::Delivered => state["end"] = json!("delivered"),
        JobEnd::Missing => state["end"] = json!("missing"),
    }
    state["warnings"] = json!(sending.warnings);
    name_destination(&mut state, sending.file.as_deref(), reached(sending).as_deref());
    state
}

/// The `__sent` field of a send that ended well, without its destination and warnings.
fn sent_state(sent: vectorcraft_cut::send::Sent) -> Value {
    with_receipt(json!({"ok": true, "bytes": sent.bytes}), sent.receipt)
}

/// `state` with `confirmed: false` when the cutter may not have taken every byte. No connection can
/// tell for certain that it has, so nothing is said then.
fn with_receipt(mut state: Value, receipt: vectorcraft_cut::send::Receipt) -> Value {
    if receipt == vectorcraft_cut::send::Receipt::Unconfirmed {
        state["confirmed"] = json!(false);
    }
    state
}

/// Adds where a send went to its `__sent` field: the `file` it was written to, or the cutter `to`.
fn name_destination(sent: &mut Value, file: Option<&str>, to: Option<&str>) {
    for (key, name) in [("file", file), ("to", to)] {
        if let Some(name) = name {
            sent[key] = json!(name);
        }
    }
}

/// The status line when Cut closes while `sending` runs: how many bytes had gone out when Cut closed,
/// or that the plotter takes the end of the job. How the send ends follows once it has ([`show_left`]).
fn closed_while_sending(sending: &Sending) -> String {
    let (sent, total) = sending.control.progress();
    if total > 0 && sent == total {
        return match reached(sending) {
            Some(to) => crate::i18n::fmt(tl!("The job was sent to {destination}. The plotter may still be taking the end."), &[("destination", &to)]),
            None => tl!("The job was sent. The plotter may still be taking the end.").to_string(),
        };
    }
    let (sent, total) = (sent.to_string(), total.to_string());
    let mut status =
        crate::i18n::fmt(tl!("Closing Cut stopped the send after {sent} of {total} bytes had been sent."), &[("sent", &sent), ("total", &total)]);
    if sending.control.program_write_attempted() {
        status.push(' ');
        status.push_str(tl!("The cutter may still cut what it received."));
    }
    status
}

/// Waits for the running send to end, for tests: the send's own thread is the handshake.
#[cfg(test)]
fn wait_for_send(app: &mut VectorcraftApp) {
    if let Some(thread) = app.cut_dialog.as_mut().and_then(|o| o.sending.as_mut()).and_then(|s| s.thread.take()) {
        let _ = thread.join();
    }
}

/// The panel settings the Cutter Panel rows of `fields` give: an unset row, or [`KEEP`], leaves
/// that setting out. An error names a value the panel does not take.
#[cfg(not(target_arch = "wasm32"))]
fn panel_settings_of(fields: &DialogFields) -> Result<vectorcraft_cut::gcc::PanelSettings, String> {
    use vectorcraft_cut::gcc::{BladeOffset, PanelSettings};
    let whole = |key: &str, what: &str, max: f64| -> Result<Option<u32>, String> {
        match fields.number(key) {
            None => Ok(None),
            Some(v) if v.is_finite() && v.fract() == 0.0 && (0.0..=max).contains(&v) => Ok(Some(v as u32)),
            Some(v) => Err(format!("the {what} must be a whole number from 0 to {max}, not {v}")),
        }
    };
    let place = |key: &str, what: &str| whole(key, what, f64::from(u8::MAX)).map(|v| v.and_then(|v| u8::try_from(v).ok()));
    let blade_offset = match fields.text("panelBladeOffset") {
        None | Some(KEEP) => None,
        Some(um) => Some(um.parse().ok().and_then(BladeOffset::from_um).ok_or_else(|| format!("{um:?} µm is not a blade offset the panel lists"))?),
    };
    Ok(PanelSettings {
        blade_offset,
        force_g: whole("panelForce", "force", f64::from(u32::MAX))?,
        vector_quality: place("panelQuality", "vector quality")?,
        smoothing: place("panelSmoothing", "smoothing")?,
        auto_unroll: place("panelAutoUnroll", "auto unroll")?,
        ..PanelSettings::default()
    })
}

/// Read Panel Settings or Write Panel Settings (`action`): starts the request in the background
/// over the connection the open dialog's fields name. An error when a send or another request
/// runs, the machine is not a GCC one, the connection is a file, or a setting is refused.
#[cfg(not(target_arch = "wasm32"))]
fn start_panel(app: &mut VectorcraftApp, action: &'static str) -> Result<(), String> {
    use vectorcraft_cut::device::Connection;
    use vectorcraft_cut::gcc::Series;
    use vectorcraft_cut::panel;

    sync_panel_target(app);
    require_canceled_worker_finished(app)?;
    let catalog = app.cut_dialog.as_ref().map(|o| Arc::clone(&o.catalog)).ok_or("Cut is not open")?;
    if app.cut_dialog.as_ref().is_some_and(|o| o.sending.is_some()) {
        return Err(PANEL_WHILE_SENDING.into());
    }
    if app.cut_dialog.as_ref().is_some_and(|o| o.panel.is_some()) {
        return Err("the cutter's panel is being read or written already".into());
    }
    let fields = fields_of(app).ok_or("Cut is not open")?;
    let machine = catalog.machine(&fields).map(|m| m.id.clone()).ok_or("choose a GCC machine to read or write its panel settings")?;
    let series = Series::of_id(&machine).ok_or("choose a GCC machine to read or write its panel settings")?;
    let connection = connection(&catalog, &fields)?;
    if matches!(connection, Connection::File { .. }) {
        return Err("a cutter's panel is read and written over a USB, serial or network connection, not a file".into());
    }
    let settings = if action == PANEL_WRITE {
        let settings = panel_settings_of(&fields)?;
        // Refused here, before anything is opened, so the reason shows at once.
        vectorcraft_cut::gcc::panel_settings(series, &settings).map_err(|e| e.to_string())?;
        Some(settings)
    } else {
        None
    };
    let target = (machine, connection.clone());
    let control = Arc::new(vectorcraft_cut::send::Control::default());
    let (tell, done) = mpsc::channel();
    let shared = Arc::clone(&control);
    let ctx = app.ui_ctx.clone();
    let thread = std::thread::Builder::new()
        .name("vectorcraft-cut-panel".into())
        .spawn(move || {
            let open = || connection.open(&shared);
            let result = match settings {
                Some(settings) => panel::write(open, series, &settings, &shared).map(PanelDone::Wrote),
                None => panel::read(open, &shared).map(PanelDone::Read),
            };
            // The dialog may have closed, and the receiver with it.
            let _ = tell.send(result.map_err(|e| e.to_string()));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        })
        .map_err(|e| e.to_string())?;
    if let Some(open) = app.cut_dialog.as_mut() {
        open.panel = Some(PanelJob { action, target, control, done, thread: Some(thread) });
    }
    set_field(app, EARLIER_PANEL, None);
    set_field(app, PANEL, Some(FieldValue::Json(json!({"running": action}))));
    Ok(())
}

/// The web build reaches no cutter, so the panel buttons start nothing.
#[cfg(target_arch = "wasm32")]
fn start_panel(_: &mut VectorcraftApp, _: &'static str) -> Result<(), String> {
    Ok(())
}

/// Read Panel Settings or Write Panel Settings pressed: starts the request and shows why it could
/// not start. Only the person at the keyboard reads or writes a cutter's panel: a press that
/// automation sent starts nothing.
fn panel_pressed(app: &mut VectorcraftApp, action: &'static str) {
    if app.automation_is_acting() {
        app.status(PANEL_BY_PERSON.to_string());
        set_field(app, PANEL, Some(FieldValue::Json(json!({"ok": false, "action": action, "message": PANEL_BY_PERSON}))));
        return;
    }
    if let Err(message) = start_panel(app, action) {
        set_field(app, PANEL, Some(FieldValue::Json(json!({"ok": false, "action": action, "message": message}))));
    }
}

/// Shows how the running panel request ended, once it has: after a read, the rows take the
/// settings the cutter reported.
fn show_panel(app: &mut VectorcraftApp) {
    sync_panel_target(app);
    let Some(job) = app.cut_dialog.as_mut().and_then(|o| o.panel.as_mut()) else { return };
    let Some(result) = panel_result(job) else { return };
    if let Some(thread) = job.thread.take() {
        // The thread has sent its result, so it ends at once.
        let _ = thread.join();
    }
    let action = job.action;
    #[cfg(not(target_arch = "wasm32"))]
    let target = job.target.clone();
    if let Some(open) = app.cut_dialog.as_mut() {
        open.panel = None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let current = app.cut_dialog.as_ref().and_then(|open| {
            let fields = fields_of(app)?;
            let machine = open.catalog.machine(&fields)?;
            Some((machine.id.clone(), connection(&open.catalog, &fields).ok()?))
        });
        if current.as_ref() != Some(&target) {
            set_field(app, PANEL, None);
            return;
        }
    }
    let state = match result {
        #[cfg(not(target_arch = "wasm32"))]
        Ok(PanelDone::Wrote(receipt)) => panel_written(receipt),
        #[cfg(not(target_arch = "wasm32"))]
        Ok(PanelDone::Read(report)) => {
            let c = report.conditions;
            let mut unread = report.unread;
            let offset = c.blade_offset.map_or_else(
                || {
                    unread.push(format!("the blade offset, {} µm, is not one the panel lists", c.blade_offset_um));
                    KEEP.to_string()
                },
                |o| o.um().to_string(),
            );
            set_field(app, "panelBladeOffset", Some(FieldValue::Text(offset)));
            set_field(app, "panelForce", Some(FieldValue::Number(f64::from(c.force_g))));
            let places = [
                ("panelQuality", "vector quality", c.vector_quality),
                ("panelSmoothing", "smoothing", c.smoothing),
                ("panelAutoUnroll", "auto unroll", c.auto_unroll),
            ];
            for (key, what, value) in places {
                let place = u8::try_from(value).ok().map(|v| FieldValue::Number(f64::from(v)));
                if place.is_none() {
                    unread.push(format!("the {what}, {value}, is past the places a panel list has"));
                }
                set_field(app, key, place);
            }
            let media = report.media.map(|m| json!([m.width_mm, m.length_mm]));
            json!({"ok": true, "action": action, "model": report.model, "media": media, "unread": unread})
        }
        Err(message) => json!({"ok": false, "action": action, "message": message}),
    };
    set_field(app, PANEL, Some(FieldValue::Json(state)));
}

fn panel_result(job: &PanelJob) -> Option<Result<PanelDone, String>> {
    match job.done.try_recv() {
        Ok(result) => Some(result),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => Some(Err("the panel request stopped".to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn panel_written(receipt: vectorcraft_cut::send::Receipt) -> Value {
    with_receipt(json!({"ok": true, "action": PANEL_WRITE}), receipt)
}

/// Waits for the running panel request to end, for tests: its own thread is the handshake.
#[cfg(test)]
fn wait_for_panel(app: &mut VectorcraftApp) {
    if let Some(thread) = app.cut_dialog.as_mut().and_then(|o| o.panel.as_mut()).and_then(|p| p.thread.take()) {
        let _ = thread.join();
    }
}

/// The tool settings and connection in `fields`.
fn tools_of(fields: &DialogFields) -> DialogFields {
    let mut out = DialogFields::new();
    for key in machine_keys() {
        if let Some(v) = fields.get(key) {
            out.set(key, v.clone());
        }
    }
    out
}

/// Loads the selected machine's settings when the machine changes and returns the updated
/// fields and whether the machine changed. It keeps settings whose values changed or that
/// the request named alongside the machine, including settings given their current values.
fn synced(app: &mut VectorcraftApp, fields: DialogFields) -> (DialogFields, bool) {
    let named = app.dialogs().and_then(|d| d.with(|h| h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.take_named())));
    let named = named.unwrap_or_default();
    let Some(open) = app.cut_dialog.as_ref() else { return (fields, false) };
    let catalog = Arc::clone(&open.catalog);
    let machine = catalog.machine(&fields).map(|m| m.id.clone());
    let mut out = fields;
    let chosen = machine != open.machine;
    if chosen && let Some(id) = &machine {
        let json = preset(app, &catalog, id);
        let probe = DialogFields::from_pairs([("machine", id.as_str())]);
        let loaded = form::fields_of(&rows(&catalog, &probe), &json);
        for key in machine_keys() {
            if out.get(key) != open.tools.get(key) || named.iter().any(|n| n == key) {
                continue;
            }
            let value = loaded.get(key).cloned();
            match &value {
                Some(v) => out.set(key, v.clone()),
                None => {
                    out.remove(key);
                }
            }
            set_field(app, key, value);
        }
    }
    if let Some(open) = app.cut_dialog.as_mut() {
        open.machine = machine;
        open.tools = tools_of(&out);
    }
    (out, chosen)
}

/// Loads tool settings for a newly chosen machine and clears panel state for a changed target.
/// Returns the dialog's updated fields.
fn sync_machine(app: &mut VectorcraftApp, fields: DialogFields) -> DialogFields {
    let (fields, _) = synced(app, fields);
    sync_panel_target(app);
    fields_of(app).unwrap_or(fields)
}

/// Raw target fields, so an incomplete or invalid connection also invalidates panel state.
fn panel_target(fields: &DialogFields) -> [Option<FieldValue>; 8] {
    ["machine", "connection", "usbDevice", "serialPort", "baud", "flow", "address", "devicePath"].map(|key| fields.get(key).cloned())
}

/// Clears settings and results from the previous target before another action can use them.
fn sync_panel_target(app: &mut VectorcraftApp) {
    let Some(fields) = fields_of(app) else { return };
    let target = panel_target(&fields);
    let Some(open) = app.cut_dialog.as_mut() else { return };
    if open.panel_target == target {
        return;
    }
    open.panel_target = target;
    if let Some(panel) = open.panel.take() {
        let catalog = Arc::clone(&open.catalog);
        leave_panel(app, panel, &catalog);
    }
    for key in PANEL_KEYS.into_iter().chain([PANEL]) {
        set_field(app, key, None);
    }
}

/// Before each `ui.dialog.set`: synchronizes machine settings and panel state from earlier requests,
/// so the fields the next request names are judged against that request alone.
pub(crate) fn sync(app: &mut VectorcraftApp) {
    if app.cut_dialog.is_some()
        && let Some(fields) = fields_of(app)
    {
        let fields = sync_machine(app, fields);
        note_target(app, &fields);
        let acting = app.automation_is_acting();
        if let Some(open) = app.cut_dialog.as_mut() {
            open.set_by_automation = acting;
        }
    }
}

/// Notes who changed the machine or the connection in `fields`, those of the open dialog: after
/// automation did, the dialog names the destination until the person changes one of them.
fn note_target(app: &mut VectorcraftApp, fields: &DialogFields) {
    let acting = app.automation_is_acting();
    let target = panel_target(fields);
    let Some(open) = app.cut_dialog.as_mut() else { return };
    let by_automation = std::mem::take(&mut open.set_by_automation) || acting;
    if open.target == target {
        return;
    }
    open.target = target;
    let catalog = Arc::clone(&open.catalog);
    let changed = by_automation.then(|| chosen_destination(&catalog, fields).unwrap_or_default());
    set_field(app, CHANGED, changed.map(FieldValue::Text));
}

/// The name of the cutter, file or device that `fields` send to, when they name one.
#[cfg(not(target_arch = "wasm32"))]
fn chosen_destination(catalog: &Catalog, fields: &DialogFields) -> Option<String> {
    match connection(catalog, fields).ok()? {
        vectorcraft_cut::device::Connection::File { path } => Some(path.to_string_lossy().into_owned()),
        cutter => destination(catalog, &cutter),
    }
}

/// The web build has no connection.
#[cfg(target_arch = "wasm32")]
fn chosen_destination(_: &Catalog, _: &DialogFields) -> Option<String> {
    None
}

/// Once per frame while Cut is open: answers Dry Run, loads a newly chosen machine's tool settings, and
/// runs `cut.preview` again when the fields, the selection or the document have changed.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    show_left(app);
    let Some(open) = app.cut_dialog.take() else { return };
    let Some(action) =
        app.dialogs().and_then(|dialogs| dialogs.with(|h| h.get_mut_by_id::<HostedParamDialog>(dialog_id(KIND)).map(|d| d.take_action())))
    else {
        close_open(app, open);
        return;
    };
    let catalog = Arc::clone(&open.catalog);
    let Some(fields) = fields_of(app) else {
        close_open(app, open);
        return;
    };
    app.cut_dialog = Some(open);
    let fields = sync_machine(app, fields);
    note_target(app, &fields);
    // A Dry Run refusal stays shown when the preview below is made again in the same frame.
    let mut refused = false;
    if action.as_deref() == Some(DRY_RUN)
        && let Err(e) = dry_run(app)
    {
        set_field(app, ERROR, Some(FieldValue::Text(e)));
        refused = true;
    }
    match action.as_deref() {
        Some(SEND) => {
            // Use the stage shown by the footer, before show_sending reads the worker's latest stage.
            let (action, button) = send_button(&fields);
            if button.is_enabled() && !pressed_on_other(ctx, action) {
                send_pressed(app, action);
            }
        }
        Some(PANEL_READ) => panel_pressed(app, PANEL_READ),
        Some(PANEL_WRITE) => panel_pressed(app, PANEL_WRITE),
        Some(PANEL_STOP) => {
            if let Some(panel) = app.cut_dialog.as_ref().and_then(|o| o.panel.as_ref()).or_else(|| app.left_cut_panel.as_ref().map(|left| &left.job))
            {
                panel.control.stop_waiting();
            }
        }
        Some(STOP_EARLIER) => {
            if let Some(left) = &app.left_cut_send {
                left.control.stop_waiting();
            }
        }
        _ => {}
    }
    let earlier = app.left_cut_send.as_ref().filter(|_| left_running(app)).map(|left| reached(left).unwrap_or_default());
    if fields.text(EARLIER) != earlier.as_deref() {
        set_field(app, EARLIER, earlier.clone().map(FieldValue::Text));
    }
    show_sending(app);
    show_panel(app);
    if earlier.is_some() || app.left_cut_panel.is_some() || app.cut_dialog.as_ref().is_some_and(|o| o.sending.is_some() || o.panel.is_some()) {
        ctx.request_repaint_after(SEND_REDRAW);
    }
    let p = params(&catalog, &fields);
    let Some(key) = preview_key(app, &p) else {
        // The old preview and its error belong to the document that closed.
        if let Some(open) = app.cut_dialog.as_mut() {
            let had_preview = open.shown.take().is_some();
            open.transcript = None;
            if had_preview && !refused {
                set_field(app, ERROR, None);
            }
        }
        set_field(app, PREVIEW, None);
        set_field(app, TRANSCRIPT, None);
        return;
    };
    let Some(open) = app.cut_dialog.as_mut() else { return };
    // A program shown from other settings, art or selection is no longer the one OK would write, even
    // when the preview shown is still the current one.
    let stale = open.transcript.as_ref().is_some_and(|made| *made != key);
    if stale {
        open.transcript = None;
    }
    if open.shown.as_ref() == Some(&key) {
        if stale {
            set_field(app, TRANSCRIPT, None);
        }
        return;
    }
    open.shown = Some(key);
    match app.session.execute("cut.preview", &p) {
        Ok(reply) => {
            set_field(app, PREVIEW, Some(FieldValue::Json(reply)));
            if !refused {
                set_field(app, ERROR, None);
            }
        }
        Err(e) => {
            set_field(app, PREVIEW, None);
            set_field(app, ERROR, Some(FieldValue::Text(e.to_string())));
        }
    }
    if stale {
        set_field(app, TRANSCRIPT, None);
    }
}

/// A JSON number as text with at most `decimals` digits after the point.
fn shown(v: &Value, decimals: usize) -> String {
    let n = v.as_f64().unwrap_or(0.0);
    let text = format!("{n:.decimals$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text }
}

/// The cut order of `cut.preview`'s reply `p` as text: where each of the first [`ORDER_SHOWN`] toolpaths starts on the
/// media, mm from the paper's top-left corner as the preview draws it, numbered in cut order, and how many more follow.
/// `None` without toolpaths.
fn cut_order(p: &Value) -> Option<String> {
    let paths = p["mediaPaths"].as_array().filter(|a| !a.is_empty())?;
    let (ox, oy) = media_origin_mm(p);
    let at = |v: &Value, offset: f64| shown(&json!(v.as_f64().unwrap_or(0.0) + offset), 1);
    let starts: Vec<String> =
        paths.iter().take(ORDER_SHOWN).enumerate().map(|(i, path)| format!("{} ({}, {})", i + 1, at(&path[0][0], ox), at(&path[0][1], oy))).collect();
    let mut order = crate::i18n::fmt(tl!("Cut order, by start point in mm: {starts}."), &[("starts", &starts.join("; "))]);
    if paths.len() > ORDER_SHOWN {
        order.push(' ');
        order.push_str(&crate::i18n::fmt(tl!("{n} more paths follow."), &[("n", &(paths.len() - ORDER_SHOWN).to_string())]));
    }
    Some(order)
}

/// Reports the media dimensions available in the Cut preview.
fn media_summary(p: &Value) -> String {
    match (p["mediaWidth"].as_f64(), p["mediaLength"].as_f64()) {
        (Some(w), Some(l)) => {
            crate::i18n::fmt(tl!("Media: {width} × {length} mm."), &[("width", &shown(&json!(w), 1)), ("length", &shown(&json!(l), 1))])
        }
        (Some(w), None) => crate::i18n::fmt(tl!("Media: {width} mm wide."), &[("width", &shown(&json!(w), 1))]),
        (None, Some(l)) => crate::i18n::fmt(tl!("Media: {length} mm long."), &[("length", &shown(&json!(l), 1))]),
        (None, None) => tl!("No media size: the preview shows the cut's own box.").to_string(),
    }
}

/// The preview row: the toolpaths on the media, their cut order as text, the job's numbers, its warnings or the reason it is refused, the
/// machine's notes, and the last Dry Run's program.
fn preview_ui(ui: &mut egui::Ui, fields: &mut DialogFields, cx: &mut CustomContext, catalog: &Catalog) -> egui::Response {
    note_press(ui.ctx(), send_button(fields).0);
    let preview = match fields.get(PREVIEW) {
        Some(FieldValue::Json(v)) => Some(v.clone()),
        _ => None,
    };
    let error = fields.text(ERROR).map(|e| crate::i18n::message(crate::i18n::current(), e));
    let transcript = match fields.get(TRANSCRIPT) {
        Some(FieldValue::Json(v)) => Some(v.clone()),
        _ => None,
    };
    let json = |key: &str| match fields.get(key) {
        Some(FieldValue::Json(v)) => Some(v.clone()),
        _ => None,
    };
    let (sending, sent) = (json(SENDING), json(SENT));
    let machine = catalog.machine(fields).cloned().unwrap_or_default();
    let mut stop_earlier = false;
    let shown = Stack::new()
        .show(ui, |ui, _| {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(panel) = json(EARLIER_PANEL)
                && earlier_panel_ui(ui, &panel)
            {
                cx.request_action(PANEL_STOP);
            }
            if let Some(p) = &preview {
                let drawn = p.clone();
                Picture::painter(tl!("Toolpaths on the media"), ThumbAspect::new(4, 3), move |cx, rect| paint_toolpaths(cx, rect, &drawn))
                    .extent(PictureSize::Sample(ThumbSize::Large))
                    .show(ui);
                let minutes = p["seconds"].as_f64().unwrap_or(0.0) / 60.0;
                let summary = crate::i18n::fmt(
                    tl!("Paths: {paths}. Cut: {cut} mm. Travel: {travel} mm. About {minutes} min at {speed} mm/s."),
                    &[
                        ("paths", &p["pathCount"].to_string()),
                        ("cut", &shown(&p["cutLength"], 1)),
                        ("travel", &shown(&p["travelLength"], 1)),
                        ("minutes", &shown(&json!(minutes), 1)),
                        ("speed", ESTIMATE_SPEED),
                    ],
                );
                Text::new(summary).show(ui);
                if let Some(order) = cut_order(p) {
                    Text::new(order).show(ui);
                }
                Text::new(media_summary(p)).show(ui);
                for warning in p["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), warning)).layout(NoticeLayout::Inline).show(ui);
                }
            }
            if let Some(e) = &error {
                Notice::new(Tone::Bad, e.clone()).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
            if !machine.verified {
                Notice::new(Tone::Info, tl!("These machine settings have not been checked on the machine itself.").to_string())
                    .layout(NoticeLayout::Inline)
                    .show(ui);
            }
            if !machine.notes.is_empty() {
                Text::new(tl!(machine.notes.as_str()).to_string()).show(ui);
            }
            let previewed = preview.as_ref().and_then(|p| p["warnings"].as_array().cloned()).unwrap_or_default();
            stop_earlier = send_ui(ui, sending.as_ref(), sent.as_ref(), &previewed, fields.text(EARLIER), fields.text(CHANGED));
            if let Some(t) = &transcript {
                let lines: Vec<&str> = t["transcript"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let total = t["lines"].as_u64().unwrap_or(lines.len() as u64);
                Text::new(crate::i18n::fmt(
                    tl!("Dry run: {lines} commands, {bytes} bytes. Nothing was sent."),
                    &[("lines", &total.to_string()), ("bytes", &t["bytes"].to_string())],
                ))
                .show(ui);
                // The encoding's own warnings, which the preview above does not have.
                let previewed = preview.as_ref().and_then(|p| p["warnings"].as_array().cloned()).unwrap_or_default();
                for warning in t["warnings"].as_array().into_iter().flatten().filter(|w| !previewed.contains(w)).filter_map(Value::as_str) {
                    Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), warning)).layout(NoticeLayout::Inline).show(ui);
                }
                let mut code = lines.iter().take(SHOWN_LINES).copied().collect::<Vec<_>>().join("\n");
                if total > SHOWN_LINES as u64 {
                    code.push('\n');
                    code.push_str(&crate::i18n::fmt(tl!("… {n} more lines"), &[("n", &(total - SHOWN_LINES as u64).to_string())]));
                }
                Stack::new().scroll(Scroll::vertical()).room_height(160.0).show(ui, |ui, _| {
                    SelectableText::new(tl!("Program"), &code).mono().multiline().show(ui);
                });
            }
        })
        .output;
    if stop_earlier {
        cx.request_action(STOP_EARLIER);
    }
    shown
}

/// What Send shows on the desktop: that sending is experimental, the destination that automation chose
/// (`changed`), the send of a Cut closed before that still runs (`earlier`), then the running send's
/// stage and progress, or how the last send ended with the job's warnings that the preview
/// (`previewed`) does not show. Returns whether Stop Waiting was pressed for the earlier send.
fn send_ui(
    ui: &mut egui::Ui,
    sending: Option<&Value>,
    sent: Option<&Value>,
    previewed: &[Value],
    earlier: Option<&str>,
    changed: Option<&str>,
) -> bool {
    if cfg!(target_arch = "wasm32") {
        return false;
    }
    Notice::new(Tone::Info, tl!("Sending to a cutter is experimental: it has not been tried on a machine yet.").to_string())
        .layout(NoticeLayout::Inline)
        .show(ui);
    if let Some(to) = changed {
        let text = match to {
            "" => tl!("The connection was changed by automation.").to_string(),
            to => crate::i18n::fmt(tl!("The connection was changed by automation: {destination}."), &[("destination", to)]),
        };
        Notice::new(Tone::Warn, text).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
    let mut stop = false;
    if let Some(to) = earlier {
        let text = match to {
            "" => tl!("The plotter is still taking the end of an earlier job. A new job can be sent after that.").to_string(),
            to => crate::i18n::fmt(
                tl!("The plotter at {destination} is still taking the end of an earlier job. A new job can be sent after that."),
                &[("destination", to)],
            ),
        };
        Notice::new(Tone::Info, text).layout(NoticeLayout::Inline).show(ui);
        stop = Button::new(tl!("Stop Waiting")).show(ui).clicks > 0;
    }
    if let Some(s) = sending {
        let (done, total) = (s["sent"].as_u64().unwrap_or(0), s["total"].as_u64().unwrap_or(0));
        let stage = match s["stage"].as_str().unwrap_or_default() {
            "waiting" => tl!("Waiting for the cutter to be ready…").to_string(),
            "findingMarks" => tl!("Waiting for the cutter to find the registration marks…").to_string(),
            "sending" => sending_text(s["to"].as_str(), done, total),
            CONFIRMING => tl!("Waiting for the plotter to take the rest of the job…").to_string(),
            STOPPING => tl!("Stopping…").to_string(),
            CLOSING => tl!("Closing the connection…").to_string(),
            _ => tl!("Opening the connection…").to_string(),
        };
        Text::new(stage).show(ui);
        let fraction = if total == 0 { 0.0 } else { done as f32 / total as f32 };
        Progress::new(fraction).show(ui);
        if s["stalled"] == true {
            Notice::new(Tone::Info, waiting_text(s)).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        }
    } else if let Some(s) = sent {
        if s["ok"].as_bool() == Some(true) {
            let tone = match (s["end"] == "missing", s["confirmed"] == false) {
                (true, _) => Tone::Warn,
                (false, true) => Tone::Info,
                (false, false) => Tone::Good,
            };
            Notice::new(tone, sent_text(s)).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        } else {
            Notice::new(Tone::Bad, failed_text(s)).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            if let Some(partial) = partial_text(s) {
                Notice::new(Tone::Warn, partial).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
        }
        for warning in s["warnings"].as_array().into_iter().flatten().filter(|w| !previewed.contains(w)).filter_map(Value::as_str) {
            Notice::new(Tone::Warn, crate::i18n::message(crate::i18n::current(), warning)).layout(NoticeLayout::Inline).show(ui);
        }
    }
    stop
}

/// What a running send (`s`, the `__sending` field) that waits for the plotter waits for, and what the
/// button does then.
fn waiting_text(s: &Value) -> String {
    match (s["stage"].as_str(), s["to"].as_str()) {
        (Some(CONFIRMING), Some(to)) => crate::i18n::fmt(
            tl!("All bytes were sent to {destination}. The plotter may still be taking the end. Stop Waiting can cut it off."),
            &[("destination", to)],
        ),
        (Some(CONFIRMING), None) => {
            tl!("All bytes were sent. The plotter may still be taking the end. Stop Waiting can cut it off.").to_string()
        }
        (Some(STOPPING), _) => {
            tl!("The plotter has not taken the end of the job yet. After Stop Waiting, the blade may still be down.").to_string()
        }
        _ => tl!(
            "The plotter takes no data at the moment. It may be paused or busy with a long cut. Cancel Send stops sending; the plotter still cuts what it has received."
        )
        .to_string(),
    }
}

/// How far a running send to the cutter `to` is.
fn sending_text(to: Option<&str>, sent: u64, total: u64) -> String {
    let (sent, total) = (sent.to_string(), total.to_string());
    match to {
        Some(to) => {
            crate::i18n::fmt(tl!("Sending to {destination}: {sent} of {total} bytes."), &[("destination", to), ("sent", &sent), ("total", &total)])
        }
        None => crate::i18n::fmt(tl!("Sending: {sent} of {total} bytes."), &[("sent", &sent), ("total", &total)]),
    }
}

/// Why a send (`s`, the `__sent` field) failed or did not start, with the cutter it went to.
fn failed_text(s: &Value) -> String {
    let message = crate::i18n::message(crate::i18n::current(), s["message"].as_str().unwrap_or_default());
    match s["to"].as_str() {
        Some(to) => crate::i18n::fmt(tl!("Sending to {destination} stopped: {reason}"), &[("destination", to), ("reason", &message)]),
        None => message,
    }
}

/// What a send that ended well (`s`, the `__sent` field) reports: the bytes sent to the cutter,
/// whether the cutter confirmed them and whether Stop Waiting may have cut off the end, or the bytes written to the file or device a `file` connection
/// names, which may not be a cutter.
fn sent_text(s: &Value) -> String {
    let bytes = s["bytes"].to_string();
    let mut text = match (s["file"].as_str(), s["to"].as_str()) {
        (Some(file), _) => crate::i18n::fmt(tl!("Wrote {bytes} bytes to {file}."), &[("bytes", &bytes), ("file", file)]),
        (None, Some(to)) => crate::i18n::fmt(tl!("Sent {bytes} bytes to {destination}."), &[("bytes", &bytes), ("destination", to)]),
        (None, None) => crate::i18n::fmt(tl!("Sent {bytes} bytes to the cutter."), &[("bytes", &bytes)]),
    };
    if s["confirmed"] == false {
        text.push(' ');
        text.push_str(tl!("The plotter has not confirmed that it took all of them."));
    }
    if s["end"] == "missing" {
        text.push(' ');
        text.push_str(tl!("The blade may still be down. Lift it on the plotter before the next job."));
    }
    text
}

/// What is known of a job of which a part had gone out when its send (`s`, the `__sent` field) failed or
/// was canceled: how far it got, a lower bound as the write that failed may have taken more, and
/// whether the blade is lifted.
fn partial_text(s: &Value) -> Option<String> {
    match s["end"].as_str() {
        Some("delivered") => Some(
            tl!("The blade lifts when the plotter reaches the end of what it received. To stop the cut, use the plotter's own panel.").to_string(),
        ),
        Some("missing") => {
            let blade =
                tl!("The plotter did not take the end of the job, so the blade may still be down. Lift it on the plotter before the next job.");
            Some(received_text(s).map_or_else(|| blade.to_string(), |received| format!("{received} {blade}")))
        }
        _ => received_text(s),
    }
}

/// How a send that has ended (`s`, the `__sent` field) is told in the status line.
fn ended_text(s: &Value) -> String {
    if s["ok"].as_bool() == Some(true) {
        return sent_text(s);
    }
    let failed = failed_text(s);
    partial_text(s).map_or_else(|| failed.clone(), |partial| format!("{}. {partial}", failed.trim_end_matches('.')))
}

/// How much of the job had gone out before a send (`s`, the `__sent` field) failed.
fn received_text(s: &Value) -> Option<String> {
    let sent = s["sent"].as_u64().unwrap_or(0);
    if sent == 0 {
        return (s["programWriteAttempted"].as_bool() == Some(true))
            .then(|| tl!("The cutter may have received part of the job before the send failed and may still cut what it received.").to_string());
    }
    let sent = sent.to_string();
    let total = s["total"].as_u64().unwrap_or(0).to_string();
    Some(crate::i18n::fmt(
        tl!("At least {sent} of {total} bytes had gone out before the send failed; the cutter may still cut what it received."),
        &[("sent", &sent), ("total", &total)],
    ))
}

/// The toolpaths of `cut.preview`'s reply `p` in `rect`: the media (or the cut's box when the reply has no media
/// size) as paper with its edges, the head-up moves in gray, and the cuts shading from blue to red in cut order.
fn paint_toolpaths(cx: &ContentPainterCx, rect: Rect, p: &Value) {
    let (paths, travel) = on_paper(p);
    let (width, length) = media_extent_mm(p, &travel);
    let scale = (f64::from(rect.width()) / width).min(f64::from(rect.height()) / length);
    let (w, h) = ((width * scale) as f32, (length * scale) as f32);
    let paper = Rect::from_min_size(pos2(rect.center().x - w / 2.0, rect.center().y - h / 2.0), egui::vec2(w, h));
    let at = |(x, y): (f64, f64)| pos2(paper.left() + (x * scale) as f32, paper.top() + (y * scale) as f32);
    let thin = cx.stroke_width(StrokeWidth::Thin);
    let mut shapes = vec![
        egui::Shape::rect_filled(paper, 0.0, MEDIA_PAPER),
        egui::Shape::line_segment([paper.left_top(), paper.left_bottom()], Stroke::new(thin, MEDIA_EDGE)),
        egui::Shape::line_segment([paper.right_top(), paper.right_bottom()], Stroke::new(thin, MEDIA_EDGE)),
        egui::Shape::line_segment([paper.left_top(), paper.right_top()], Stroke::new(thin, MEDIA_EDGE)),
    ];
    shapes.extend(travel.iter().map(|[a, b]| egui::Shape::line_segment([at(*a), at(*b)], Stroke::new(thin, TRAVEL_INK))));
    let last = paths.len().saturating_sub(1).max(1) as f32;
    let medium = cx.stroke_width(StrokeWidth::Medium);
    for (i, path) in paths.iter().enumerate() {
        let ink = FIRST_CUT.lerp_to_gamma(LAST_CUT, i as f32 / last);
        shapes.push(egui::Shape::line(path.iter().copied().map(at).collect(), Stroke::new(medium, ink)));
    }
    cx.data_shapes(shapes);
}

/// Where the media coordinates of `cut.preview`'s reply `p` start on the paper, mm from its top-left corner: with
/// registration marks the reply measures from the first mark, else from the paper's corner.
fn media_origin_mm(p: &Value) -> (f64, f64) {
    let origin = &p["registration"]["origin"];
    (origin[0].as_f64().unwrap_or(0.0), origin[1].as_f64().unwrap_or(0.0))
}

/// A point on the paper, mm from its top-left corner.
type PaperMm = (f64, f64);

/// The toolpaths and head-up moves of `cut.preview`'s reply `p`, mm from the paper's top-left corner.
fn on_paper(p: &Value) -> (Vec<Vec<PaperMm>>, Vec<[PaperMm; 2]>) {
    let (ox, oy) = media_origin_mm(p);
    let point = |v: &Value| Some((v.get(0)?.as_f64()? + ox, v.get(1)?.as_f64()? + oy));
    let paths =
        p["mediaPaths"].as_array().into_iter().flatten().map(|path| path.as_array().into_iter().flatten().filter_map(point).collect()).collect();
    let travel = p["mediaTravel"].as_array().into_iter().flatten().filter_map(|m| Some([point(m.get(0)?)?, point(m.get(1)?)?])).collect();
    (paths, travel)
}

/// The media the preview draws, mm: across, the whole media's width; along the feed, the farthest
/// the cut or the head's travel (`travel`, on the paper: [`on_paper`]) reaches (HP-GL's travel starts at the media's
/// bottom), with a margin, up to the media's length.
fn media_extent_mm(p: &Value, travel: &[[(f64, f64); 2]]) -> (f64, f64) {
    let bounds = p["bounds"].as_array().map(|b| b.iter().filter_map(Value::as_f64).collect::<Vec<_>>()).unwrap_or_default();
    let (ox, oy) = media_origin_mm(p);
    let (right, bottom) = (bounds.get(2).copied().unwrap_or(1.0) + ox, bounds.get(3).copied().unwrap_or(1.0) + oy);
    let reach = travel.iter().flatten().map(|&(_, y)| y).fold(bottom, f64::max);
    let width = p["mediaWidth"].as_f64().unwrap_or(right).max(right).max(1.0);
    let length = (reach * 1.1).max(1.0).min(p["mediaLength"].as_f64().unwrap_or(f64::INFINITY).max(reach));
    (width, length)
}

#[cfg(test)]
mod tests;
