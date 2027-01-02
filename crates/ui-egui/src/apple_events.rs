//! Apple events: other programs open, save, export and close documents, read their basic properties and
//! run the app's own scripts through AppleScript. The terms are in `apple_events/VectorCraft.sdef`.
//!
//! This module is the part that works the same on every system: an event as plain values ([`Event`],
//! [`Desc`]), the objects its specifiers name and the answer ([`EventReply`]). The macOS app converts
//! the system's descriptors to these values and back (`apps/vectorcraft/src/mac_apple_events.rs`).
//!
//! Events are automation. They run only while other automation may use the window
//! ([`VectorcraftApp::run_control`]'s channel), through the control channel's own methods, with the files that
//! a session without folders of its own may use ([`VectorcraftApp::event_roots`]). An event never waits for an answer in the window: where the menu command
//! would ask, the event fails and says so. The one exception is a script, whose own dialogs the person
//! answers.
//!
//! The codes, object specifiers and error numbers are the public ones:
//! <https://developer.apple.com/library/archive/documentation/AppleScript/Conceptual/AppleScriptLangGuide/>
//! and <https://developer.apple.com/documentation/coreservices/apple_events>.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use craft::automation::dialogs::open_ids;
use craft::automation::{ControlRequest, Reply};
use craft::ui::dialog::DialogId;
use craft::ui::runtime::motion::Instant;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::{self, SaveMode};
use vectorcraft_engine::file_access::{self, AutomationRoots};
use vectorcraft_engine::{DocState, EngineError};

use crate::dialogs::confirm::REPLACE_FILES;
use crate::{VectorcraftApp, control, io, opening, unsaved};

#[cfg(test)]
mod tests;

/// The scripting dictionary, which the app's bundle holds as `Contents/Resources/VectorCraft.sdef`.
pub const DICTIONARY: &str = include_str!("apple_events/VectorCraft.sdef");

/// A four-character code as the system stores it.
pub const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

/// The codes this module reads and writes.
mod codes {
    use super::code;

    pub const DIRECT: u32 = code(b"----");
    pub const FILE_PARAM: u32 = code(b"kfil");
    pub const FORMAT_PARAM: u32 = code(b"fltp");
    pub const SAVING_PARAM: u32 = code(b"savo");
    pub const CLASS_PARAM: u32 = code(b"kocl");
    pub const TYPE_PARAM: u32 = code(b"rtyp");

    pub const APPLICATION: u32 = code(b"capp");
    pub const DOCUMENT: u32 = code(b"docu");
    pub const PROPERTY: u32 = code(b"prop");
    pub const FILE: u32 = code(b"file");
    pub const ALIAS: u32 = code(b"alis");
    pub const FILE_URL: u32 = code(b"furl");

    pub const BY_INDEX: u32 = code(b"indx");
    pub const BY_NAME: u32 = code(b"name");
    pub const BY_ID: u32 = code(b"ID  ");
    pub const FIRST: u32 = code(b"firs");
    pub const MIDDLE: u32 = code(b"midd");
    pub const LAST: u32 = code(b"last");
    pub const ANY: u32 = code(b"any ");
    pub const ALL: u32 = code(b"all ");

    pub const NAME: u32 = code(b"pnam");
    pub const VERSION: u32 = code(b"vers");
    pub const ID: u32 = code(b"ID  ");
    pub const MODIFIED: u32 = code(b"imod");
    pub const CLASS: u32 = code(b"pcls");

    pub const YES: u32 = code(b"yes ");
    pub const NO: u32 = code(b"no  ");
    pub const ASK: u32 = code(b"ask ");
}

/// The events the app answers, as (class, id).
pub const EVENTS: [(u32, u32); 8] = [
    (code(b"core"), code(b"getd")),
    (code(b"core"), code(b"cnte")),
    (code(b"core"), code(b"doex")),
    (code(b"core"), code(b"save")),
    (code(b"core"), code(b"clos")),
    (code(b"VCft"), code(b"open")),
    (code(b"VCft"), code(b"expo")),
    (code(b"misc"), code(b"dosc")),
];

/// A value of an event or of its answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Desc {
    /// No value: AppleScript's `missing value`, and the application itself in a specifier.
    Missing,
    Text(String),
    Int(i32),
    Bool(bool),
    /// A class, a property, an enumerator or an ordinal such as `every`.
    Code(u32),
    File(PathBuf),
    List(Vec<Desc>),
    Object(Box<Specifier>),
    /// A value of a type (its code) that no event here takes.
    Other(u32),
}

/// An object specifier: the `want` that `key` names by `form` among the elements of `from`.
#[derive(Clone, Debug, PartialEq)]
pub struct Specifier {
    pub want: u32,
    pub form: u32,
    pub key: Desc,
    pub from: Desc,
}

/// One Apple event.
#[derive(Clone, Debug)]
pub struct Event {
    pub class: u32,
    pub id: u32,
    /// Every parameter that came with the event, also those its command does not take.
    pub params: Vec<(u32, Desc)>,
    /// The object of the `tell` block the command stands in, used when it names no object itself.
    pub subject: Desc,
}

/// Why an event failed: the error number and message a script's `on error` gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventError {
    pub number: i32,
    pub message: String,
}

impl EventError {
    fn new(number: i32, message: impl Into<String>) -> Self {
        Self { number, message: message.into() }
    }

    /// `errAEEventFailed`: the app could not do it.
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(-10000, message)
    }

    /// [`Self::failed`] for a command that came while [`MAX_WAITING`] others waited.
    fn too_many() -> Self {
        Self::failed(format!("The command did not run, because {MAX_WAITING} commands that came before it still wait. Send it again later."))
    }

    /// `errAECoercionFail`: a value is of the wrong type.
    pub fn wrong_type(message: impl Into<String>) -> Self {
        Self::new(-1700, message)
    }

    /// `errAEParamMissed`: a parameter is missing, or one is not used.
    fn parameter(message: impl Into<String>) -> Self {
        Self::new(-1715, message)
    }

    /// `errAENoSuchObject`.
    fn no_object(message: impl Into<String>) -> Self {
        Self::new(-1728, message)
    }

    /// `errAEPrivilegeError`: automation may not use the window. The message names the switch that decides:
    /// with the suite's `AI-MCP` flag, Preferences shows neither of its own, but a saved Allow Agent Control
    /// that is off still refuses.
    fn not_allowed(agents: Option<&crate::agents::Agents>) -> Self {
        Self::new(
            -10004,
            match agents.filter(|agents| agents.mcp_flag()) {
                Some(agents) if agents.allowed() && !agents.settings().allow_agent_control => {
                    "VectorCraft does not let other programs control it. Allow Agent Control is off in its saved agent settings."
                }
                Some(_) => "VectorCraft does not let other programs control it. Turn on the ArtCraft Launcher's Settings › AI agents switch.",
                None => {
                    "VectorCraft does not let other programs control it. Turn on “Let AI agents use this window” and Allow Agent Control in Preferences › AI Integrations."
                }
            },
        )
    }
}

/// An event's answer: its value, if it has one, or its error.
pub type EventReply = Result<Option<Desc>, EventError>;

/// An event for the app to answer once on `reply`.
pub struct EventRequest {
    /// What the other program asks for.
    pub event: Event,
    /// Where the answer goes.
    pub reply: Sender<EventReply>,
    /// When the system delivered the event; the app may take it much later.
    received: Instant,
}

impl EventRequest {
    /// A request for `event`, received now.
    pub fn new(event: Event, reply: Sender<EventReply>) -> Self {
        Self { event, reply, received: craft::ui::runtime::motion::now() }
    }
}

/// How long after its arrival an event may still start.
const WAIT: Duration = Duration::from_secs(60);

/// How many events wait at most while the app is not ready to run them.
const MAX_WAITING: usize = 100;

/// The events the app takes and those it has not answered yet.
#[derive(Default)]
pub(crate) struct AppleEvents {
    requests: Option<Receiver<EventRequest>>,
    /// The events that arrived and have not run, oldest first. They wait for the control channel,
    /// plug-ins, startup scripts or the menus.
    held: VecDeque<EventRequest>,
    /// The answer of `do script`, held until its run ends.
    script: Option<ScriptWait>,
}

impl AppleEvents {
    /// Keeps `first` waiting before the events that came after it, and answers those past [`MAX_WAITING`], the newest,
    /// with an error.
    fn keep_waiting(&mut self, first: EventRequest) {
        self.held.push_front(first);
        for request in self.held.drain(self.held.len().min(MAX_WAITING)..) {
            let _ = request.reply.send(Err(EventError::too_many()));
        }
    }
}

struct ScriptWait {
    reply: Sender<EventReply>,
    /// The number of the run ([`vectorcraft_engine::Session::script_run_count`]).
    run: u64,
    /// The files the event that started the script may use.
    roots: Option<Arc<AutomationRoots>>,
}

/// What an event did.
enum Outcome {
    Done(Option<Desc>),
    /// It started a script, which goes on over the next frames.
    Script,
}

impl VectorcraftApp {
    /// Answers the Apple events that arrive on `requests`.
    pub fn with_apple_events(mut self, requests: Receiver<EventRequest>) -> Self {
        self.set_apple_events(requests);
        self
    }

    /// [`Self::with_apple_events`] for an app that stays where it is.
    pub fn set_apple_events(&mut self, requests: Receiver<EventRequest>) {
        self.apple_events.requests = Some(requests);
    }
}

/// Once per frame, after the running script's slice and before the control requests, which may start
/// another run: answers the script that ended and runs the events that arrived.
pub(crate) fn poll(app: &mut VectorcraftApp, ctx: &egui::Context) {
    finish_script(app);
    loop {
        let events = &mut app.apple_events;
        events.held.extend(events.requests.iter().flat_map(Receiver::try_iter));
        let Some(request) = events.held.pop_front() else { return };
        if let Access::Refused(e) = access(app) {
            let _ = request.reply.send(Err(e));
            continue;
        }
        // Before the check whether the app is ready: a command whose minute has ended does not run, even
        // when the app became ready for it in this pass.
        if app.instant() >= request.received + WAIT {
            let _ = request.reply.send(Err(EventError::failed("VectorCraft was busy for a minute, so the command did not run.")));
            continue;
        }
        if app.channel.is_none()
            || app.session.plugins_loading()
            || (startup_scripts_run(app) && !request.event.only_reads())
            || (app.menus.behind() && !app.viewport_hidden(ctx))
            || app.any_file_work_waits(ctx)
        {
            app.apple_events.keep_waiting(request);
            ctx.request_repaint();
            return;
        }
        // What a request that may use any file left open in the window keeps its own access.
        app.use_agent_folders();
        let roots = app.event_roots();
        // One event's steps run together, so no other work changes the front document between them.
        let answer = match app.with_event_origin(roots.clone(), |app| run(app, ctx, &request.event)) {
            Ok(Ok(Outcome::Done(value))) => Ok(value),
            Ok(Ok(Outcome::Script)) => {
                app.apple_events.script = Some(ScriptWait { reply: request.reply, run: app.session.script_run_count(), roots });
                ctx.request_repaint();
                continue;
            }
            Ok(Err(e)) => Err(e),
            Err(panic) => {
                app.session.set_replaying(false);
                Err(EventError::failed(format!("internal error: {panic} (please report this bug)")))
            }
        };
        let _ = request.reply.send(answer);
    }
}

/// Whether startup scripts run, or wait between two of their runs, which have no name yet. The program
/// that launched the app did not start them, so its commands wait for them, except those that only read.
fn startup_scripts_run(app: &VectorcraftApp) -> bool {
    app.session.script_running() && (app.session.startup_script_running() || app.session.script_name().is_none())
}

/// Whether other programs may use the window.
enum Access {
    Open,
    /// The person allows it and the control server is still starting, as it is when a script launches
    /// the app.
    Starting,
    Refused(EventError),
}

fn access(app: &VectorcraftApp) -> Access {
    if app.channel.is_some() {
        return Access::Open;
    }
    let agents = app.agents.as_deref();
    let Some(agents) = agents.filter(|agents| agents.lets_control()) else {
        return Access::Refused(EventError::not_allowed(agents));
    };
    let status = agents.status();
    match &status.problem {
        _ if status.starting => Access::Starting,
        Some(problem) => Access::Refused(EventError::failed(format!("Other programs cannot control VectorCraft now. {problem}"))),
        None => Access::Refused(EventError::not_allowed(Some(agents))),
    }
}

/// Answers `do script` once its run ended.
fn finish_script(app: &mut VectorcraftApp) {
    let Some(wait) = app.apple_events.script.take() else { return };
    let same_run = app.session.script_run_count() == wait.run;
    let access = access(app);
    if same_run && (app.session.script_running() || matches!(access, Access::Starting)) {
        app.apple_events.script = Some(wait);
        return;
    }
    let report = if let Access::Refused(e) = access {
        Err(e)
    } else if same_run {
        // The report names files as both the event that started the script and an event now may see them: the folders can
        // have changed since.
        let roots = match (&wait.roots, app.event_roots()) {
            (Some(started), Some(now)) => Some(started.intersect(&now)),
            (started, now) => started.clone().or(now),
        };
        let report = file_access::confine(roots.as_ref(), || vectorcraft_engine::guard::catch_panic(|| app.session.shown_script_report()));
        report.unwrap_or_default().ok_or_else(no_report).and_then(|r| script_answer(&r))
    } else {
        Err(no_report())
    };
    let _ = wait.reply.send(report);
}

fn no_report() -> EventError {
    EventError::failed("The script ended, but its result is no longer available.")
}

/// What `do script` answers for a run's `report`: the lines it wrote to the Script Console, or its error.
fn script_answer(report: &Value) -> EventReply {
    if report["ok"] == false {
        let message = report["message"].as_str().unwrap_or("the script failed");
        let line = report["line"].as_u64().unwrap_or(0);
        return Err(EventError::failed(if line > 0 { format!("{message} (line {line})") } else { message.to_owned() }));
    }
    if ["droppedLines", "truncatedLines"].iter().any(|k| report["console"][k].as_u64().is_some_and(|n| n > 0)) {
        return Err(EventError::failed("The script ran to its end, but it wrote more than the Script Console keeps, so its output is not complete."));
    }
    let lines: Vec<&str> = report.pointer("/console/lines").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    Ok((!lines.is_empty()).then(|| Desc::Text(lines.join("\n"))))
}

/// Refuses `path` when the event may not read or write it, and says where the folders are set.
fn allow(app: &VectorcraftApp, path: &str, access: file_access::Access) -> Result<(), EventError> {
    let checked = match access {
        file_access::Access::Read => file_access::check_read(path),
        file_access::Access::Write => file_access::check_write(path),
    };
    checked.map_err(|e| outside(app, e))
}

/// [`allow`] for writing `path`, the file of a document. Its place is not in the error: the event did not name it.
fn allow_own_file(app: &VectorcraftApp, path: &str) -> Result<(), EventError> {
    allow(app, path, file_access::Access::Write).map_err(|e| {
        if any_file_event() {
            return e;
        }
        outside(
            app,
            "Not saved: the document's own file can't be found, or is not in a folder that programs may save files to. Say where to save it, with in"
                .into(),
        )
    })
}

/// Whether the event that runs has any file while the setting is on, and none otherwise.
fn any_file_event() -> bool {
    file_access::current().is_some_and(|roots| roots.is_any_file())
}

/// Where the folders of a window started with `--control` come from.
const LAUNCH_FOLDERS: &str = "The folders are those VectorCraft was started with: --automation-read-root and --automation-write-root.";
/// Where the folders of any other window are set.
const SAVED_FOLDERS: &str = "A person sets the folders in Preferences › AI Integrations.";

/// The error for a file outside the event's folders: `why`, and where the folders are set.
fn outside(app: &VectorcraftApp, why: String) -> EventError {
    // Without folders of its own, `why` names the setting.
    if any_file_event() {
        return EventError::failed(why);
    }
    let launched = app.agents.as_ref().is_none_or(|agents| agents.status().launch_flags);
    EventError::failed(format!("{why}. {}", if launched { LAUNCH_FOLDERS } else { SAVED_FOLDERS }))
}

/// Runs `event` with the files it may use in force.
fn run(app: &mut VectorcraftApp, ctx: &egui::Context, event: &Event) -> Result<Outcome, EventError> {
    use codes::{CLASS_PARAM, DIRECT, FILE_PARAM, FORMAT_PARAM, SAVING_PARAM, TYPE_PARAM};
    let done = |value: Option<Desc>| Ok(Outcome::Done(value));
    match (&event.class.to_be_bytes(), &event.id.to_be_bytes()) {
        (b"core", b"getd") => {
            // The type that `as` asks for is a wish: AppleScript converts the answer itself.
            let [what, _] = event.take([DIRECT, TYPE_PARAM])?;
            done(Some(match what {
                // AppleScript asks the app for the file in `POSIX file p as alias`.
                Some(file @ Desc::File(_)) => file.clone(),
                _ => value_of(app, &resolve(app, what.unwrap_or(&event.subject))?)?,
            }))
        }
        (b"core", b"cnte") => {
            let [what, class] = event.take([DIRECT, CLASS_PARAM])?;
            done(Some(Desc::Int(count(app, what.unwrap_or(&event.subject), class)?)))
        }
        (b"core", b"doex") => {
            let [what] = event.take([DIRECT])?;
            done(Some(Desc::Bool(exists(app, what.unwrap_or(&event.subject))?)))
        }
        (b"VCft", b"open") => {
            let [files] = event.take([DIRECT])?;
            done(Some(open(app, files.ok_or_else(|| EventError::parameter("open artwork needs a file."))?)?))
        }
        (b"core", b"save") => {
            let [what, file] = event.take([DIRECT, FILE_PARAM])?;
            let uids = documents(app, what.unwrap_or(&event.subject))?;
            let file = one_file(&uids, file)?;
            keep_front(app, ctx, |app| uids.iter().try_for_each(|&uid| save(app, ctx, uid, file.as_deref())))?;
            done(None)
        }
        (b"core", b"clos") => {
            let [what, saving, file] = event.take([DIRECT, SAVING_PARAM, FILE_PARAM])?;
            let uids = documents(app, what.unwrap_or(&event.subject))?;
            let file = one_file(&uids, file)?;
            let saving = Saving::read(saving, file.is_some())?;
            keep_front(app, ctx, |app| uids.iter().try_for_each(|&uid| close(app, ctx, uid, saving, file.as_deref())))?;
            done(None)
        }
        (b"VCft", b"expo") => {
            let [what, file, format] = event.take([DIRECT, FILE_PARAM, FORMAT_PARAM])?;
            let uids = documents(app, what.unwrap_or(&event.subject))?;
            let file = one_file(&uids, file)?.ok_or_else(|| EventError::parameter("export needs a file to write."))?;
            let format = match format {
                None => None,
                Some(Desc::Text(format)) => Some(format.as_str()),
                Some(_) => return Err(EventError::wrong_type("The export format must be text, such as \"svg\".")),
            };
            keep_front(app, ctx, |app| uids.iter().try_for_each(|&uid| export(app, ctx, uid, &file, format)))?;
            done(None)
        }
        (b"misc", b"dosc") => {
            let [script] = event.take([DIRECT])?;
            let params = match script {
                Some(Desc::Text(source)) => json!({"source": source, "name": "AppleScript"}),
                Some(file @ (Desc::File(_) | Desc::Object(_))) => {
                    let file = path(file)?;
                    allow(app, &file, file_access::Access::Read)?;
                    json!({"path": file})
                }
                Some(_) => return Err(EventError::wrong_type("do script takes the text of a script or a script file.")),
                None => return Err(EventError::parameter("do script needs a script.")),
            };
            let started = send(app, ctx, "engine.execute", json!({"command": "script.run", "params": params}))?;
            if started["running"] == true { Ok(Outcome::Script) } else { done(script_answer(&started)?) }
        }
        _ => Err(EventError::new(-1708, "VectorCraft does not understand this command.")),
    }
}

impl Event {
    /// Whether the command is `get`, `count` or `exists`, which run while a script does.
    fn only_reads(&self) -> bool {
        self.class.to_be_bytes() == *b"core" && matches!(&self.id.to_be_bytes(), b"getd" | b"cnte" | b"doex")
    }

    /// The parameters `keys`, each `None` when the event leaves it out. A parameter not among them
    /// is an error, and so is `missing value`, so a command never runs without what it asked for.
    fn take<const N: usize>(&self, keys: [u32; N]) -> Result<[Option<&Desc>; N], EventError> {
        for (key, value) in &self.params {
            if !keys.contains(key) {
                return Err(EventError::parameter(format!("The command does not take the parameter “{}”.", shown(*key))));
            }
            if *value == Desc::Missing {
                return Err(EventError::wrong_type("The command was given missing value where it takes an object, a file or an option."));
            }
        }
        Ok(keys.map(|key| self.params.iter().find(|(k, _)| *k == key).map(|(_, value)| value)))
    }
}

/// A code as text, for an error.
fn shown(code: u32) -> String {
    String::from_utf8_lossy(&code.to_be_bytes()).into_owned()
}

/// The objects a specifier names.
#[derive(Debug)]
enum Target {
    Application,
    /// Documents, by [`DocState::uid`]: one, or `every document` and a list.
    Document(u64),
    Documents(Vec<u64>),
    /// The property with this code of the application or of documents.
    Property(Box<Target>, u32),
}

/// The uids of the open documents in the order scripts count them: the front document first, then the
/// others in the order of their tabs.
fn ordered(app: &VectorcraftApp) -> Vec<u64> {
    let front = app.session.active().map(|d| d.uid);
    front.into_iter().chain(app.session.documents().iter().map(|d| d.uid).filter(|uid| Some(*uid) != front)).collect()
}

/// The open document `uid` and its index.
fn document(app: &VectorcraftApp, uid: u64) -> Result<(usize, &DocState), EventError> {
    app.session.documents().iter().enumerate().find(|(_, d)| d.uid == uid).ok_or_else(|| EventError::no_object("The document is no longer open."))
}

/// The objects `desc` names now.
fn resolve(app: &VectorcraftApp, desc: &Desc) -> Result<Target, EventError> {
    let specifier = match desc {
        Desc::Missing => return Ok(Target::Application),
        Desc::Object(specifier) => specifier,
        Desc::List(items) => {
            let mut uids: Vec<u64> = Vec::new();
            for item in items {
                for uid in documents(app, item)? {
                    if !uids.contains(&uid) {
                        uids.push(uid);
                    }
                }
            }
            return Ok(Target::Documents(uids));
        }
        _ => return Err(EventError::wrong_type("The command takes a document.")),
    };
    let from = resolve(app, &specifier.from)?;
    match (specifier.want, from) {
        (codes::PROPERTY, from) => match (&specifier.key, from) {
            (_, Target::Property(..)) => Err(EventError::no_object("A property has no properties.")),
            (Desc::Code(property), from) if specifier.form == codes::PROPERTY => Ok(Target::Property(Box::new(from), *property)),
            _ => Err(bad_key()),
        },
        (codes::DOCUMENT, Target::Application) => select(app, specifier),
        (codes::APPLICATION, Target::Application) => Ok(Target::Application),
        (want, _) => Err(EventError::no_object(format!("VectorCraft has no “{}” there.", shown(want)))),
    }
}

/// `errAEBadKeyForm`: a way to name an object that documents do not support.
fn bad_key() -> EventError {
    EventError::new(-10002, "Name a document by its number, name or id, or use every document.")
}

/// The documents a document specifier names among the open ones.
fn select(app: &VectorcraftApp, specifier: &Specifier) -> Result<Target, EventError> {
    let docs = ordered(app);
    let found = match (specifier.form, &specifier.key) {
        (codes::BY_INDEX, Desc::Code(codes::ALL)) => return Ok(Target::Documents(docs)),
        (codes::BY_INDEX, Desc::Code(codes::FIRST | codes::ANY)) => docs.first().copied(),
        (codes::BY_INDEX, Desc::Code(codes::LAST)) => docs.last().copied(),
        (codes::BY_INDEX, Desc::Code(codes::MIDDLE)) => docs.get(docs.len().saturating_sub(1) / 2).copied(),
        // Counted from 1, or from the end when negative; 0 names none.
        (codes::BY_INDEX, Desc::Int(n)) => {
            let place = usize::try_from(n.unsigned_abs()).unwrap_or(usize::MAX);
            let index = if *n < 0 { docs.len().checked_sub(place) } else { place.checked_sub(1) };
            index.and_then(|i| docs.get(i)).copied()
        }
        (codes::BY_ID, Desc::Int(id)) => u64::try_from(*id).ok().filter(|id| docs.contains(id)),
        (codes::BY_NAME, Desc::Text(name)) => docs.iter().copied().find(|uid| document(app, *uid).is_ok_and(|(_, d)| d.title() == *name)),
        _ => return Err(bad_key()),
    };
    found.map(Target::Document).ok_or_else(|| EventError::no_object("There is no such document."))
}

/// The documents a command acts on; the application or a property is an error.
fn documents(app: &VectorcraftApp, desc: &Desc) -> Result<Vec<u64>, EventError> {
    match resolve(app, desc)? {
        Target::Document(uid) => Ok(vec![uid]),
        Target::Documents(uids) => Ok(uids),
        Target::Application => Err(EventError::parameter("The command needs a document, such as document 1.")),
        Target::Property(..) => Err(EventError::wrong_type("The command takes a document.")),
    }
}

/// The specifier of document `uid`, which names it for as long as it is open.
fn reference(uid: u64) -> Result<Desc, EventError> {
    let key = Desc::Int(document_id(uid)?);
    Ok(Desc::Object(Box::new(Specifier { want: codes::DOCUMENT, form: codes::BY_ID, key, from: Desc::Missing })))
}

/// The id scripts see for document `uid`.
fn document_id(uid: u64) -> Result<i32, EventError> {
    i32::try_from(uid).map_err(|_| EventError::failed("The document's id is too large for a script."))
}

/// What `get` answers for `target`.
fn value_of(app: &VectorcraftApp, target: &Target) -> EventResult {
    match target {
        Target::Application => Ok(Desc::Missing),
        Target::Document(uid) => reference(*uid),
        Target::Documents(uids) => uids.iter().map(|uid| reference(*uid)).collect::<Result<_, _>>().map(Desc::List),
        Target::Property(of, property) => match &**of {
            Target::Application => match *property {
                codes::NAME => Ok(Desc::Text("VectorCraft".into())),
                codes::VERSION => Ok(Desc::Text(env!("CARGO_PKG_VERSION").into())),
                codes::CLASS => Ok(Desc::Code(codes::APPLICATION)),
                _ => Err(no_property(*property)),
            },
            Target::Document(uid) => document_property(app, *uid, *property),
            Target::Documents(uids) => uids.iter().map(|uid| document_property(app, *uid, *property)).collect::<Result<_, _>>().map(Desc::List),
            Target::Property(..) => Err(no_property(*property)),
        },
    }
}

type EventResult = Result<Desc, EventError>;

fn no_property(property: u32) -> EventError {
    EventError::no_object(format!("There is no property “{}”.", shown(property)))
}

fn document_property(app: &VectorcraftApp, uid: u64, property: u32) -> EventResult {
    let (_, doc) = document(app, uid)?;
    match property {
        codes::NAME => Ok(Desc::Text(doc.title())),
        codes::ID => document_id(uid).map(Desc::Int),
        codes::MODIFIED => Ok(Desc::Bool(unsaved::has_unsaved_changes(app, doc))),
        // A converted or recovered document has no file of its own until it is saved. A file outside
        // the read roots is left out, as control replies leave it out.
        codes::FILE => Ok(doc
            .path
            .as_deref()
            .filter(|p| !doc.converted && !doc.recovered && file_access::check_read(p).is_ok())
            .map_or(Desc::Missing, |p| Desc::File(PathBuf::from(p)))),
        codes::CLASS => Ok(Desc::Code(codes::DOCUMENT)),
        _ => Err(no_property(property)),
    }
}

/// `count of documents` (the documents themselves) or `count each document of` the application (`class`).
fn count(app: &VectorcraftApp, desc: &Desc, class: Option<&Desc>) -> Result<i32, EventError> {
    let n = match (resolve(app, desc)?, class) {
        (Target::Application, Some(Desc::Code(codes::DOCUMENT))) => app.session.documents().len(),
        (Target::Application, Some(Desc::Code(_))) => return Err(EventError::no_object("VectorCraft counts only documents.")),
        (Target::Application, _) => return Err(EventError::parameter("Say what to count, such as every document.")),
        // A document has no elements.
        (Target::Document(_), Some(Desc::Code(_))) => 0,
        (Target::Document(_), _) => 1,
        (Target::Documents(uids), None | Some(Desc::Code(codes::DOCUMENT))) => uids.len(),
        _ => return Err(EventError::wrong_type("VectorCraft counts only documents.")),
    };
    Ok(i32::try_from(n).unwrap_or(i32::MAX))
}

/// Whether the object `desc` names is there; a specifier of a kind the app does not read is an error.
fn exists(app: &VectorcraftApp, desc: &Desc) -> Result<bool, EventError> {
    match resolve(app, desc).and_then(|target| value_of(app, &target)) {
        Ok(_) => Ok(true),
        Err(e) if e.number == EventError::no_object("").number => Ok(false),
        Err(e) => Err(e),
    }
}

/// The absolute path of a file parameter: a file, or text that is a full path on this system. On macOS
/// a full path starts with `/`; on Windows it also names its drive or share.
fn path(desc: &Desc) -> Result<String, EventError> {
    let text = match desc {
        Desc::File(path) => path.to_str(),
        Desc::Text(text) => Some(text.as_str()),
        // `file "…"` with a name the system did not turn into a file.
        Desc::Object(s) if matches!(s.want, codes::FILE | codes::ALIAS | codes::FILE_URL) && s.form == codes::BY_NAME && s.from == Desc::Missing => {
            match &s.key {
                Desc::Text(text) => Some(text.as_str()),
                _ => None,
            }
        }
        _ => None,
    };
    text.filter(|t| Path::new(t).is_absolute())
        .map(str::to_owned)
        .ok_or_else(|| EventError::wrong_type("Give a file by its full path, such as POSIX file \"/Users/me/art.svg\"."))
}

/// The path of the `file` parameter, which names one file and so takes one document.
fn one_file(uids: &[u64], file: Option<&Desc>) -> Result<Option<String>, EventError> {
    let Some(file) = file else { return Ok(None) };
    if uids.len() != 1 {
        return Err(EventError::parameter("Name exactly one document to write to a file."));
    }
    path(file).map(Some)
}

/// Runs a control method as a control client would, and gives its result. A reply that says a question
/// opened in the window is an error, and the question closes with Cancel.
fn send(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value) -> Result<Value, EventError> {
    let before = open_questions(app);
    let result = answer(app, ctx, method, params)?;
    if result["pending"].is_null() {
        return Ok(result);
    }
    for id in open_questions(app).into_iter().rev().filter(|id| !before.contains(id)) {
        answer(app, ctx, "ui.dialog.cancel", json!({"dialog": id.value().to_string()}))?;
    }
    Err(EventError::failed(if result["pending"] == REPLACE_FILES {
        "Not written: the command would replace files that are there beside the one you named. Write to another folder, or remove them first."
    } else {
        "The command was not done: VectorCraft would ask a question about it."
    }))
}

/// The dialogs that automation can answer, the top one last.
fn open_questions(app: &VectorcraftApp) -> Vec<DialogId> {
    app.dialogs().map(|dialogs| dialogs.with(|host| open_ids(host))).unwrap_or_default()
}

/// The result of a control method, which may say that a question opened.
fn answer(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value) -> Result<Value, EventError> {
    let (request, _answer) = ControlRequest::new(method, params);
    let Reply::Done(mut reply) = control::handle(app, ctx, &request) else {
        return Err(EventError::failed("VectorCraft did not finish the command at once."));
    };
    if reply["ok"] != true {
        return Err(EventError::failed(reply["error"].as_str().unwrap_or("The command failed.")));
    }
    Ok(reply["result"].take())
}

/// Runs `act`, which may bring other documents to the front, and then shows the document that was in
/// front before it, if that one is still open.
fn keep_front<T>(
    app: &mut VectorcraftApp,
    ctx: &egui::Context,
    act: impl FnOnce(&mut VectorcraftApp) -> Result<T, EventError>,
) -> Result<T, EventError> {
    let front = app.session.active().map(|d| d.uid);
    let result = act(app);
    if let Some(front) = front.filter(|uid| document(app, *uid).is_ok()) {
        let back = bring(app, ctx, front);
        return result.and_then(|value| back.map(|()| value));
    }
    result
}

/// Makes document `uid` the front one, unless the person's work holds the front document in place.
fn bring(app: &mut VectorcraftApp, ctx: &egui::Context, uid: u64) -> Result<(), EventError> {
    if app.session.active().is_some_and(|d| d.uid == uid) {
        return Ok(());
    }
    refuse_busy(app)?;
    let (index, _) = document(app, uid)?;
    send(app, ctx, "engine.execute", json!({"command": "document.activate", "params": {"index": index}})).map(|_| ())
}

/// Refuses to work on documents between two slices of a running script, and while a run of a plug-in that calls commands
/// goes on. Each holds the documents until it ends.
fn refuse_while_held(app: &VectorcraftApp) -> Result<(), EventError> {
    if app.session.script_running() {
        return Err(EventError::failed(EngineError::Busy.to_string()));
    }
    if app.session.plugin_calls_open() {
        return Err(EventError::failed(EngineError::PluginBusy.to_string()));
    }
    Ok(())
}

/// Refuses to change or close the front document while a script, a plug-in run, a dialog or a drag acts on it. The dialogs
/// about the app's own update act on none.
fn refuse_busy(app: &mut VectorcraftApp) -> Result<(), EventError> {
    refuse_while_held(app)?;
    if opening::may_switch_for_automation(app) {
        return Ok(());
    }
    Err(EventError::failed("VectorCraft cannot open, change to or close a document while a dialog is open or a drag goes on."))
}

/// Refuses to write the front document while a script or a plug-in run holds it, a dialog may show a preview in it or a
/// drag is not finished: the file would hold a change that was never made, or part of one. Typing in progress
/// is written, as any save writes it.
fn refuse_unfinished(app: &VectorcraftApp) -> Result<(), EventError> {
    refuse_while_held(app)?;
    let dragging = app.session.active().is_some_and(|doc| doc.interaction.as_ref().is_some_and(|it| it.label != "Typing"));
    if dragging || app.dialog_stops_automation() {
        return Err(EventError::failed("VectorCraft cannot write a document while a dialog is open or a drag goes on."));
    }
    Ok(())
}

/// Makes document `uid` the front one, ready to be written. The files being written in the background
/// come first: a save of the document still running would look like another program's change, and a
/// queued save may open a question, which must find its own document in front.
fn bring_to_write(app: &mut VectorcraftApp, ctx: &egui::Context, uid: u64) -> Result<(), EventError> {
    refuse_unfinished(app)?;
    unsaved::finish_pending(app);
    bring(app, ctx, uid)?;
    refuse_unfinished(app)
}

/// Refuses to write `path` over the file the front document was read from when that would lose what
/// reading it left out; the window's own commands ask.
fn refuse_loss(app: &VectorcraftApp, path: &str) -> Result<(), EventError> {
    match app.session.active().and_then(|doc| fileio::overwrite_losses(doc, path, &Value::Null)) {
        Some(losses) => Err(EventError::failed(format!(
            "Not written: opening this file left out what VectorCraft can't read yet ({}), and replacing it would lose that. Write to another file.",
            fileio::losses_summary(losses)
        ))),
        None => Ok(()),
    }
}

/// Opens each file, and answers with its document, or with a list for a list of files.
fn open(app: &mut VectorcraftApp, files: &Desc) -> EventResult {
    let Desc::List(files) = files else { return open_one(app, &path(files)?) };
    // Every path is read first, so a value that is no file opens nothing.
    let paths: Vec<String> = files.iter().map(path).collect::<Result<_, _>>()?;
    paths.iter().map(|p| open_one(app, p)).collect::<Result<_, _>>().map(Desc::List)
}

fn open_one(app: &mut VectorcraftApp, path: &str) -> EventResult {
    refuse_busy(app)?;
    allow(app, path, file_access::Access::Read)?;
    // `app.open` asks how some files come in, which nobody may be there to answer.
    let opened = io::open_unasked(app, path).map_err(EventError::failed)?;
    let index = opened["index"].as_u64().and_then(|i| usize::try_from(i).ok());
    match index.and_then(|i| app.session.documents().get(i)) {
        Some(doc) => reference(doc.uid),
        None => Err(EventError::failed("The file did not open as a document.")),
    }
}

/// Saves document `uid` to its own file, or to `file`, which becomes its file.
fn save(app: &mut VectorcraftApp, ctx: &egui::Context, uid: u64, file: Option<&str>) -> Result<(), EventError> {
    bring_to_write(app, ctx, uid)?;
    let mut params = file.map_or_else(|| json!({}), |file| json!({"path": file}));
    let asked = json!({"path": file, "acknowledgeLoss": true});
    let plan = fileio::save_plan(&app.session, SaveMode::Save, &asked).map_err(|e| EventError::failed(e.to_string()))?;
    let Some(target) = plan.path else {
        return Err(EventError::parameter("The document has no file yet. Say where to save it, with in."));
    };
    match file {
        Some(file) => allow(app, file, file_access::Access::Write)?,
        None => allow_own_file(app, &target)?,
    }
    refuse_loss(app, &target)?;
    // The window's Save asks before it replaces another program's version.
    if other_version(app, uid, &target) {
        return Err(EventError::failed("Not saved: another program changed the file since VectorCraft read or wrote it. Save to another file."));
    }
    params["wait"] = json!(true);
    if send(app, ctx, "app.save", params)?["cancelled"] == true {
        return Err(EventError::failed("Nothing was saved because the save was canceled."));
    }
    if app.ui.svg_source_editor.dirty_for(uid) {
        return Err(EventError::failed(SAVED_WITHOUT_DRAFT));
    }
    Ok(())
}

/// The error of a save that wrote the file without the edit in the SVG Source panel. The edit stays there.
const SAVED_WITHOUT_DRAFT: &str =
    "The document was saved without the edit in the SVG Source panel, which could not be applied. The edit is still in the panel.";

/// Whether `target` is the file of document `uid` and another program changed it.
fn other_version(app: &mut VectorcraftApp, uid: u64, target: &str) -> bool {
    io::own_file::wait_for_own_write(app, uid);
    document(app, uid).is_ok_and(|(_, doc)| doc.own_file_at(target).is_some_and(|file| file.changed()))
}

/// Writes document `uid` to `file`; `format` names the format when the file's name does not.
fn export(app: &mut VectorcraftApp, ctx: &egui::Context, uid: u64, file: &str, format: Option<&str>) -> Result<(), EventError> {
    bring_to_write(app, ctx, uid)?;
    allow(app, file, file_access::Access::Write)?;
    refuse_loss(app, file)?;
    if other_version(app, uid, file) {
        return Err(EventError::failed("Not exported: another program changed the file since VectorCraft read or wrote it. Export to another file."));
    }
    let mut params = json!({"path": file, "wait": true});
    if let Some(format) = format {
        params["format"] = json!(format);
    }
    if send(app, ctx, "app.export", params)?["cancelled"] == true {
        return Err(EventError::failed("Nothing was exported because the export was canceled."));
    }
    Ok(())
}

/// What `close` does with unsaved changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saving {
    Yes,
    No,
    /// The default. An event asks no question, so a document with unsaved changes stays open.
    Ask,
}

impl Saving {
    fn read(saving: Option<&Desc>, to_file: bool) -> Result<Self, EventError> {
        match saving {
            None if to_file => Ok(Self::Yes),
            None | Some(Desc::Code(codes::ASK)) if !to_file => Ok(Self::Ask),
            Some(Desc::Code(codes::YES)) => Ok(Self::Yes),
            Some(Desc::Code(codes::NO)) if !to_file => Ok(Self::No),
            Some(Desc::Code(codes::NO | codes::ASK)) => Err(EventError::parameter("saving in goes with saving yes.")),
            _ => Err(EventError::wrong_type("saving is yes, no or ask.")),
        }
    }
}

/// Closes document `uid`, first saving it when `saving` says so and it has changes, or to `file`.
fn close(app: &mut VectorcraftApp, ctx: &egui::Context, uid: u64, saving: Saving, file: Option<&str>) -> Result<(), EventError> {
    // The window's question about this or another document, and a drag, keep what they act on.
    refuse_busy(app)?;
    unsaved::finish_pending_of(app, uid);
    // A save that was queued may have opened a question.
    refuse_busy(app)?;
    let modified = |app: &VectorcraftApp| document(app, uid).map(|(_, d)| unsaved::has_unsaved_changes(app, d));
    if file.is_some() || (saving == Saving::Yes && modified(app)?) {
        save(app, ctx, uid, file)?;
        if modified(app)? {
            return Err(EventError::failed("The document still has unsaved changes after the save, so it was not closed."));
        }
    }
    if saving != Saving::No && modified(app)? {
        return Err(EventError::failed("The document has unsaved changes. Close it with saving yes or saving no."));
    }
    let (index, _) = document(app, uid)?;
    unsaved::close_discarding(app, index).map(|_| ()).map_err(EventError::failed)
}
