use craft::automation::ControlChannel;
use craft::automation::screenshot::{DocumentId, Finished, settle_ms};
use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::ParamsPlace;
use vectorcraft_engine::cmd::fileio::check_data_file;
use vectorcraft_engine::cmd::links::is_url;
use vectorcraft_engine::file_access::AutomationRoots;
use vectorcraft_ui_dialogs::control::{file_url_path, path_member};

use super::{VectorcraftApp, file_access};
use crate::control;
use crate::services::WriteFn;

/// Writes a capture's PNG where the app's file authority allows: through the host's writer, inside
/// the automation roots. An error shows the `path` sent as its file name only when it lies outside
/// the read root, as every reply does (`hiding`). A link to the file of a document open in `session` is
/// refused.
fn write_automation_file(
    session: &Session,
    roots: Option<&std::sync::Arc<AutomationRoots>>,
    write: &mut Option<WriteFn>,
    hiding: &control::Hiding,
    path: &str,
    png: &[u8],
) -> Result<(), String> {
    file_access::confine(roots, || {
        let written = match write {
            Some(write) => check_data_file(session, path).and_then(|()| write(path, png)),
            None => Err("no writer configured".to_owned()),
        };
        written.map_err(|error| hiding.hide_error(&error, &json!({"path": path})))
    })
}

/// Whether the `ui.dialog.*` request `req`, answered with `answer`, may have left something for the next dialog pump. A
/// refused one changed no dialog, except a `ui.dialog.set` whose `action` is `confirm` or `cancel`: its fields may be set
/// before its answer is refused. Any other `action` is refused before a field is set. A request that stopped with a panic
/// may have changed any dialog.
fn leaves_dialog_work(req: &craft::automation::ControlRequest, answer: &Result<craft::automation::Reply, String>) -> bool {
    match answer {
        Ok(craft::automation::Reply::Done(reply)) if reply["ok"] == false => {
            reply["error"].as_str().is_some_and(|error| error.starts_with(control::INTERNAL_ERROR))
                || (req.method == "ui.dialog.set" && matches!(req.params["action"].as_str(), Some("confirm" | "cancel")))
        }
        _ => true,
    }
}

/// Whether `req` runs a command that cancels files being opened or placed.
fn cancels_reading(req: &craft::automation::ControlRequest) -> bool {
    let command = req.params["command"].as_str().or(req.params["id"].as_str());
    matches!(req.method.as_str(), "engine.execute" | "ui.menu.invoke" | "command") && matches!(command, Some("file.cancelOpen" | "file.cancelPlace"))
}

/// The work that control requests left to the dialog pumps ([`VectorcraftApp::with_dialog_origin`]).
#[derive(Default)]
pub(crate) struct DialogWork {
    /// A `ui.dialog.*` request changed a dialog and no pump has taken what it left there yet.
    due: bool,
    /// A dialog pump, or what one left for later, runs as a control request, with no request waiting for what it tells.
    pumping: bool,
    /// The openings whose held OK automation gave, until the app has refused it or closed the dialog.
    automated: Vec<HeldOpening>,
    /// The openings whose held OK the person gave, likewise.
    person: Vec<HeldOpening>,
    /// The paths in the fields of the open dialogs, as of the last look at them.
    paths: Vec<DialogPaths>,
    /// Paths automation gave to dialogs that closed since the last completed pump.
    closed_given: Vec<String>,
    /// A dialog without a path from automation closed since the last completed pump.
    closed_person: bool,
    /// Text that injected input typed and a field may still commit.
    typed: TypedText,
    /// The person's own access, while the pump that runs is confined for a path that automation gave.
    #[cfg(not(target_arch = "wasm32"))]
    person_access: Option<file_access::ScopeHandle>,
}

/// The field that holds text injected input typed, while it may still commit it: a field commits when it loses the focus.
#[derive(Default)]
pub(crate) struct TypedText {
    field: Option<egui::Id>,
    /// The field had lost the focus by the end of the last pass; it can still commit in this one.
    left: bool,
}

impl TypedText {
    /// Whether a path that a field commits in this pass can be automation's.
    pub(crate) fn pending(&self) -> bool {
        self.field.is_some()
    }

    /// Looks at the focus and the input at the end of a pass of `ctx`, once its fields are drawn.
    pub(crate) fn end_pass(&mut self, ctx: &egui::Context, automated: bool) {
        use egui::{Event, Key};
        let focused = ctx.memory(|memory| memory.focused());
        let edits = |event: &Event| match event {
            Event::Text(_) | Event::Paste(_) | Event::Ime(_) | Event::Cut => true,
            Event::Key { key, pressed, .. } => *pressed && matches!(key, Key::Backspace | Key::Delete | Key::Y | Key::Z),
            _ => false,
        };
        if automated && focused.is_some() && ctx.input(|input| input.events.iter().any(edits)) {
            *self = Self { field: focused, left: false };
        } else if self.field.is_some() && self.field != focused {
            *self = Self { field: self.field.filter(|_| !self.left), left: !self.left };
        }
    }
}

/// A dialog's opening: the tag of its egui context, whose host numbers its own openings, the dialog and its serial.
type HeldOpening = (u64, DialogId, u64);

/// A file or folder that a dialog's field names: the field, then the path.
type FieldPath = (String, String);

/// The files and folders that the fields of an open dialog name.
struct DialogPaths {
    opening: HeldOpening,
    held: Vec<FieldPath>,
    /// Those of `held` that automation gave.
    given: Vec<FieldPath>,
}

/// The files and folders that `fields`, a dialog's fields by name, name ([`path_member`], and the background image of Save
/// for Web's Output Settings, which may be a web link instead).
fn paths_in(fields: Option<&Value>) -> Vec<FieldPath> {
    fn collect(v: &Value, place: ParamsPlace, names_path: bool, out: &mut Vec<String>) {
        match v {
            Value::String(s) if names_path && !s.is_empty() => out.push(s.clone()),
            Value::Array(items) => {
                let step = ParamsPlace::step(items);
                for (i, item) in items.iter().enumerate() {
                    collect(item, place.item(i, step), names_path, out);
                }
            }
            Value::Object(members) => {
                let carried = ParamsPlace::carried(members);
                for (key, item) in members {
                    let (below, names_path) = path_member(place, None, key, item, carried);
                    collect(item, below, names_path, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (field, value) in fields.and_then(Value::as_object).into_iter().flatten() {
        let (below, names_path) = path_member(ParamsPlace::top(None), Some(field), "value", value, None);
        let background = field == "backgroundImage" && value.as_str().is_some_and(|image| !is_url(image));
        let mut paths = Vec::new();
        collect(value, below, names_path || background, &mut paths);
        out.extend(paths.into_iter().map(|path| (field.clone(), path)));
    }
    out
}

/// Whether `sent`, a request's params, holds `path` at any depth, as it is or as a `file:` URL.
fn sends(sent: &Value, path: &str) -> bool {
    match sent {
        Value::String(s) => s == path || file_url_path(s).flatten().is_some_and(|named| named == path),
        Value::Array(items) => items.iter().any(|item| sends(item, path)),
        Value::Object(members) => members.values().any(|item| sends(item, path)),
        _ => false,
    }
}

impl DialogWork {
    /// Whether the dialogs hold an answer that a control request gave.
    fn is_automated(&self) -> bool {
        self.due || !self.automated.is_empty()
    }

    /// Whether what runs now goes on for a control request that may have been answered already.
    pub(crate) fn after_reply(&self) -> bool {
        self.pumping
    }

    /// Files each opening of `held` that is new since the last pump under who gave its OK, and drops those that are
    /// no longer held.
    fn note(&mut self, held: Vec<HeldOpening>, automated: bool) {
        self.automated.retain(|opening| held.contains(opening));
        self.person.retain(|opening| held.contains(opening));
        let new = held.into_iter().filter(|opening| !self.automated.contains(opening) && !self.person.contains(opening)).collect::<Vec<_>>();
        if automated { self.automated.extend(new) } else { self.person.extend(new) }
    }

    /// Confine the answer to a dialog with a path from automation. An open dialog with such a path
    /// can also start work without closing or holding an OK.
    fn confines_answers(&self) -> bool {
        if !self.closed_given.is_empty() || self.paths.iter().any(|d| !d.given.is_empty() && self.person.contains(&d.opening)) {
            return true;
        }
        let answered = self.closed_person || self.paths.iter().any(|d| d.given.is_empty() && self.person.contains(&d.opening));
        !answered && self.paths.iter().any(|d| !d.given.is_empty())
    }

    /// Tracks paths in open and closed dialogs. A new dialog inherits paths sent by the request
    /// or paths carried over from another dialog by a confined pump.
    fn note_paths(&mut self, open: Vec<(HeldOpening, Vec<FieldPath>)>, automated: bool, sent: &Value, carry_given: bool) {
        let before = std::mem::take(&mut self.paths);
        for dialog in before.iter().filter(|d| open.iter().all(|(opening, _)| *opening != d.opening)) {
            self.closed_person |= dialog.given.is_empty();
            self.closed_given.extend(dialog.given.iter().map(|(_, path)| path.clone()));
        }
        let carried = |path: &String| {
            carry_given && (self.closed_given.contains(path) || before.iter().any(|d| d.given.iter().any(|(_, given)| given == path)))
        };
        self.paths = open
            .into_iter()
            .map(|(opening, held)| {
                let known = before.iter().find(|dialog| dialog.opening == opening);
                let given = held.iter().filter(|path| match known {
                    Some(dialog) => dialog.given.contains(path) || (automated && !dialog.held.contains(path)),
                    None => (automated && sends(sent, &path.1)) || carried(&path.1),
                });
                DialogPaths { opening, given: given.cloned().collect(), held }
            })
            .collect();
    }
}

impl VectorcraftApp {
    /// Once per host iteration: answers the finished captures and runs the control requests the
    /// transport queued, each inside the automation roots. The requests that wait for injected
    /// input are answered by [`Self::poll_input`].
    pub(crate) fn run_control(&mut self, ctx: &egui::Context) {
        if self.channel.is_none() {
            return;
        }
        let host = WindowHost::of(ctx);
        let document = self.document_identity();
        let now = self.instant();
        let finished = self.channel.as_mut().map_or_else(Vec::new, |channel| {
            channel.captures.note_windows(&host, document);
            channel.captures.drain(now, document)
        });
        self.finish_captures(finished);
        let settle = settle_ms(ctx.global_style().animation_time);
        let mut handled = 0usize;
        let mut waiting_for_first_draw = false;
        while let Some(req) = self.deferred_control.take().or_else(|| self.channel.as_mut().and_then(ControlChannel::next_request)) {
            // A request held past its deadline is answered as one still queued then.
            if req.deadline.is_some_and(|deadline| self.instant() >= deadline) {
                let _ = req.reply.send(json!({"ok": false, "error": craft::automation::control::expired_error()}));
                continue;
            }
            // `ui.pointer` and `ui.tool.select` act at once, while `ui.key` and other synthetic input reach the tool
            // in a later pass: they wait for that earlier input, so a key pressed during a drag reaches its tool first.
            if matches!(req.method.as_str(), "ui.pointer" | "ui.tool.select") && !host.injected_idle() {
                self.deferred_control = Some(req);
                ctx.request_repaint();
                break;
            }
            // An automation request sees every plug-in the launch loads: what it reads or writes
            // (rendered artwork, file formats, effect lists) would otherwise depend on timing. It
            // waits in the queue while the frames install them, so the window keeps drawing; one
            // held past its deadline meanwhile is answered above as expired. The frame's poll of
            // the loads asks for the next frame.
            if self.session.plugins_loading() {
                self.deferred_control = Some(req);
                break;
            }
            // Nor does it see type laid out while the installed fonts are still being read. The
            // frames asked for meanwhile answer a request past its deadline. A request that cancels a
            // file being read reads no type and doesn't wait. It keeps its place in the queue: ahead
            // of an earlier edit, it could change what that edit acts on.
            let cancels = cancels_reading(&req);
            if self.session.awaits_fonts() && !cancels {
                self.deferred_control = Some(req);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                break;
            }
            self.session.poll_fonts();
            let _fonts = (!cancels).then(|| vectorcraft_text::FontWait::current().waiting().enter());
            // After a click the menus' states can be a frame or two older than the app: a request waits until a frame has
            // drawn the new ones, and while one waits the next frame reads them. A hidden window draws no frame to wait for.
            if self.menus.behind() && !self.viewport_hidden(ctx) {
                self.deferred_control = Some(req);
                ctx.request_repaint();
                break;
            }
            // Opening a window and capturing it may be queued together, before its first UI pass records
            // its viewport. Keep queue order and let it draw; the deadline above still bounds the wait.
            if req.method == "ui.screenshot" && matches!(self.with_control_origin(|app| control::screenshot_viewport(app, &req.params)), Ok(Ok(None)))
            {
                waiting_for_first_draw = true;
                self.deferred_control = Some(req);
                ctx.request_repaint();
                break;
            }
            let on_dialog = req.method.starts_with("ui.dialog.");
            if on_dialog {
                let automated = self.automation_is_acting();
                self.note_held_oks(automated);
            }
            // What the dialogs hold now is not this request's.
            let automated = self.automation_is_acting();
            self.note_dialog_paths(automated, &Value::Null, false);
            // Guarded per request: a panic must not stop the requests behind it.
            let answer = self.with_control_origin(|app| control::handle(app, ctx, &req));
            handled += 1;
            self.note_dialog_paths(true, &req.params, false);
            if on_dialog {
                self.dialog_work.due |= leaves_dialog_work(&req, &answer);
                self.note_held_oks(true);
            }
            let reply = match answer {
                Ok(reply) => reply,
                Err(msg) => {
                    self.session.set_replaying(false);
                    control::panicked(&msg)
                }
            };
            let document = self.document_identity();
            let now = self.instant();
            self.settle_control(req, reply, document, settle, now);
        }
        // A request above may have closed a dialog whose held OK a confirm waits on.
        self.poll_held();
        // A capture is issued only after passes settle it, and an idle window runs none; a hidden
        // one runs only this logic unless asked to paint. Newly opened targets also need a UI pass
        // to record their viewport before admission. Its readback finishes only in a later frame,
        // so frames keep coming until it is answered, as production's did. The app answers a held OK
        // only in a pass that pumps the dialogs, so frames also keep coming while a confirm waits on one.
        if waiting_for_first_draw || self.channel.as_ref().is_some_and(|channel| channel.captures.any_pending()) || !self.held_confirms.is_empty() {
            if self.viewport_hidden(ctx) {
                host.paint_while_hidden();
            }
            ctx.request_repaint();
        } else if handled > 0 && self.session.script_running() {
            // A request may have answered the dialog a run waits at, which the app idles for: the
            // next frame takes the answer and the run's next slice.
            ctx.request_repaint();
        }
        self.answer_pointer_waits(ctx);
    }

    /// Whether a control request waits for a later frame or a capture for its window to settle.
    pub(crate) fn control_waits(&self) -> bool {
        self.deferred_control.is_some() || self.channel.as_ref().is_some_and(|channel| channel.captures.any_pending())
    }

    /// The UI phase of a pass egui keeps: counts it for settling and issues the captures that are
    /// due, answering those that expired or lost their window meanwhile.
    pub(crate) fn issue_captures(&mut self, ctx: &egui::Context) {
        let document = self.document_identity();
        let now = self.instant();
        let finished = self.channel.as_mut().map_or_else(Vec::new, |channel| {
            channel.captures.note_pass();
            channel.captures.issue(&WindowHost::of(ctx), now, document)
        });
        self.finish_captures(finished);
    }

    /// Answers the requests that waited for injected input once the window host has run it, or
    /// fails them when it withdrew the input. Called at the end of a pass, after its UI, or between
    /// passes: called earlier in a pass, it would count the step the pass carries as run, and the
    /// rest of the pass would no longer read as injected (`WindowHost::injected_pass`).
    pub(crate) fn poll_input(&mut self, ctx: &egui::Context) {
        if let Some(channel) = self.channel.as_mut() {
            channel.poll_input(&WindowHost::of(ctx));
        }
    }

    /// Runs a control request or its deferred action within the configured automation roots.
    pub(crate) fn with_control_origin<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> Result<T, String> {
        let roots = self.automation_roots.clone();
        let answering_control = std::mem::replace(&mut self.ui.answering_control, true);
        let pumping = std::mem::take(&mut self.dialog_work.pumping);
        let answer = file_access::confine(roots.as_ref(), || vectorcraft_engine::guard::catch_panic(|| run(self)));
        self.dialog_work.pumping = pumping;
        self.ui.answering_control = answering_control;
        answer
    }

    /// Runs the dialog `pump` of a pass. The pumps do the work of a dialog's OK after the request that gave it has
    /// returned, so the first pump after a `ui.dialog.*` request runs as that request ([`Self::with_control_origin`]), and
    /// so does each pump while an OK that automation gave is held. A person's answer to a dialog
    /// with a path from automation also runs inside the roots.
    pub(crate) fn with_dialog_origin(&mut self, pump: impl FnOnce(&mut Self)) {
        use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

        // The OKs of the requests are filed already: one first seen here came from the pass.
        let automated = self.automation_is_acting();
        self.note_held_oks(automated);
        // A field can commit in the person's pass what injected input typed in it before.
        let typed = self.dialog_work.typed.pending();
        if let Some(ctx) = &self.ui_ctx {
            self.dialog_work.typed.end_pass(ctx, automated);
        }
        self.note_dialog_paths(automated || typed, &Value::Null, false);
        let request_pump = self.dialog_work.is_automated();
        let confined = request_pump || self.dialog_work.confines_answers();
        let roots = self.automation_roots.clone().filter(|_| confined);
        let pumped = catch_unwind(AssertUnwindSafe(|| {
            if request_pump {
                self.with_control_origin(|app| {
                    app.dialog_work.pumping = true;
                    pump(app);
                })
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.dialog_work.person_access = roots.as_ref().map(|_| file_access::ScopeHandle::capture());
                }
                file_access::confine(roots.as_ref(), || pump(self));
                Ok(())
            }
        }));
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.dialog_work.person_access = None;
        }
        self.note_dialog_paths(automated, &Value::Null, roots.is_some());
        self.note_held_oks(automated);
        self.dialog_work.due = request_pump && !matches!(&pumped, Ok(Ok(())));
        match pumped {
            Ok(Ok(())) => {
                self.dialog_work.closed_given.clear();
                self.dialog_work.closed_person = false;
            }
            Ok(Err(message)) => self.caught_panic(&message),
            Err(payload) => resume_unwind(payload),
        }
    }

    /// Files the held OKs of the dialogs that were given since the last call under automation or the person.
    fn note_held_oks(&mut self, automated: bool) {
        let context = self.ui_ctx.as_ref().map_or(0, crate::graphics::context_tag);
        let held = self.dialogs().map_or_else(Vec::new, |dialogs| {
            let openings = dialogs.with(|host| host.openings());
            let held = openings.into_iter().filter(|opening| matches!(opening.held, Some(HeldOk::Waiting | HeldOk::Accepted)));
            held.map(|opening| (context, opening.id, opening.serial)).collect()
        });
        self.dialog_work.note(held, automated);
    }

    /// Looks at the paths in the open dialogs' fields and files the new ones under automation or the person
    /// ([`DialogWork::note_paths`]).
    fn note_dialog_paths(&mut self, automated: bool, sent: &Value, carry_given: bool) {
        if self.automation_roots.is_none() {
            return;
        }
        let context = self.ui_ctx.as_ref().map_or(0, crate::graphics::context_tag);
        let open = self.dialogs().map_or_else(Vec::new, |dialogs| {
            // Both lists are in opening order.
            let (openings, fields) = dialogs.with(|host| (host.openings(), host.open_dialogs()));
            openings.iter().zip(&fields).map(|(opening, dialog)| ((context, opening.id, opening.serial), paths_in(dialog.fields.as_ref()))).collect()
        });
        self.dialog_work.note_paths(open, automated, sent, carry_given);
    }

    /// The file-access scope and automation flag of the caller that gave a dialog's answer, for work that takes the answer
    /// ahead of the pass's dialog pump, or in it ([`Self::with_dialog_origin`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn answered_access(&self) -> (file_access::ScopeHandle, bool) {
        use file_access::ScopeHandle;
        let automated = self.dialog_work.is_automated();
        if !automated {
            // What asked keeps its own access: a dialog that holds a path of automation's does not confine another answer.
            return (self.dialog_work.person_access.clone().unwrap_or_else(ScopeHandle::capture), self.automation_asked());
        }
        (file_access::confine(self.automation_roots.as_ref(), ScopeHandle::capture), true)
    }

    /// Runs `f` as automation's when a request gave the answer it goes on from (`automated`), and tells the user of what
    /// fails ([`Self::reply_tells`]).
    pub(crate) fn after_reply<T>(&mut self, automated: bool, f: impl FnOnce(&mut Self) -> T) -> T {
        if !automated {
            return f(self);
        }
        let before = (self.ui.answering_control, self.dialog_work.pumping);
        (self.ui.answering_control, self.dialog_work.pumping) = (true, true);
        // A panic caught further up (the tick's guard) still turns the flags back.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(self)));
        (self.ui.answering_control, self.dialog_work.pumping) = before;
        r.unwrap_or_else(|e| std::panic::resume_unwind(e))
    }

    /// Whether a control request runs whose reply says why its work failed. What a dialog pump runs for a request that
    /// may have been answered already tells the user instead.
    pub(crate) fn reply_tells(&self) -> bool {
        self.ui.answering_control && !self.dialog_work.pumping
    }

    /// Hands the reply to `req` to the control channel ([`ControlChannel::settle_at`]). The app holds the reply of a
    /// confirm that waits for its answer to a dialog's held OK ([`craft::automation::Reply::AfterHeldOk`],
    /// [`control::HeldConfirm`]), and [`Self::poll_held`] sends it.
    pub(crate) fn settle_control(
        &mut self,
        mut req: craft::automation::ControlRequest,
        reply: craft::automation::Reply,
        document: Option<DocumentId>,
        settle: f64,
        now: craft::ui::runtime::motion::Instant,
    ) {
        let held_set = self.held_set.take();
        let before = std::mem::take(&mut self.held_before);
        let Some(channel) = self.channel.as_mut() else { return };
        if let craft::automation::Reply::AfterHeldOk { dialog, open, .. } = &reply {
            self.held_confirms.push(control::HeldConfirm::hold(&mut req, (*dialog, *open), held_set, before));
        }
        channel.settle_at(req, reply, document, settle, now);
    }

    /// Answers the `ui.dialog.confirm` replies held on a dialog's OK ([`craft::automation::Reply::AfterHeldOk`]) once
    /// the app accepted or refused it, or the dialog closed, each as its request's reply shows it
    /// ([`control::HeldConfirm::forward`]). Called after the dialog pump of a pass, before the next pass's shell
    /// closes a dialog the app accepted, and after the control requests.
    pub(crate) fn poll_held(&mut self) {
        if let Some(dialogs) = self.dialogs()
            && let Some(channel) = self.channel.as_mut()
        {
            dialogs.with(|host| channel.poll_held(host));
        }
        // An accepted OK that only unlocked a PDF keeps its dialog, which the next request can reach.
        crate::dialogs::import_pdf::turn_to_pages(self);
        if self.held_confirms.is_empty() {
            return;
        }
        // What a reply hides is read once, and only when an answer has come under a read root.
        let hiding = std::cell::OnceCell::new();
        let roots = self.automation_roots.clone();
        let mut held = std::mem::take(&mut self.held_confirms);
        let app = &*self;
        file_access::confine(roots.as_ref(), || held.retain(|confirm| confirm.forward(|| hiding.get_or_init(|| control::deferred_hiding(app)))));
        self.held_confirms = held;
    }

    /// Answers the `ui.pointer` replies held on the tool's edit ([`control::PointerWait`]). The canvas
    /// checks on the tool each pass it is drawn; this checks too, for passes without it.
    fn answer_pointer_waits(&mut self, ctx: &egui::Context) {
        // Those whose events the canvas's check made go first, before this check makes the input
        // held after them.
        control::answer_pointer_waits(self);
        if self.pointer_waits.is_empty() {
            return;
        }
        if self.session.tool_editing() {
            let r = self.session.tool_poll(self.view_info(), false);
            crate::canvas::apply_requests(self, r);
        }
        control::answer_pointer_waits(self);
        if !self.pointer_waits.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// Replies to finished captures; a capture with a path is written by [`write_automation_file`].
    fn finish_captures(&mut self, finished: Vec<Finished>) {
        if finished.is_empty() {
            return;
        }
        let hiding = control::deferred_hiding(self);
        let roots = self.automation_roots.clone();
        let (session, write) = (&self.session, &mut self.services.write);
        if let Some(channel) = self.channel.as_mut() {
            channel.finish_captures(finished, &mut |path, png| write_automation_file(session, roots.as_ref(), write, &hiding, path, png));
        }
    }

    /// The active document's identity: its process-unique uid and revision. A capture records it
    /// at admission and issuance and refuses to answer with a different document or undo state.
    pub(super) fn document_identity(&self) -> Option<DocumentId> {
        self.session.active().map(|document| DocumentId::new(document.uid, document.revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screenshot does not replace the drawing that is open, through a link that was made after the request.
    #[test]
    fn a_capture_keeps_the_open_drawing_behind_a_link() {
        let dir = vectorcraft_testkit::TempDir::new("capture-link");
        let (own, link) = (dir.join("drawing.svg"), dir.join("shot.png"));
        std::fs::write(&own, b"the original").unwrap();
        std::fs::hard_link(&own, &link).unwrap();
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.session.add_document(crate::testing::two_stacks(), Some(own.to_string_lossy().into_owned()));
        let hiding = control::deferred_hiding(&app);
        let mut write: Option<WriteFn> = Some(Box::new(|path, png| std::fs::write(path, png).map_err(|e| e.to_string())));
        let mut capture = |path: &std::path::Path| write_automation_file(&app.session, None, &mut write, &hiding, &path.to_string_lossy(), b"png");
        let error = capture(&link).unwrap_err();
        assert!(error.contains("the file of an open document"), "{error}");
        assert_eq!(std::fs::read(&own).unwrap(), b"the original");
        assert_eq!(capture(&dir.join("other.png")), Ok(()));
    }

    /// A dialog that opened since the last look holds a path of automation's only when the request that ran sent it, as
    /// a path or a `file:` URL at any depth. In a dialog known before, every new path is of whoever acted.
    #[test]
    fn a_new_dialogs_path_is_automations_only_when_the_request_sent_it() {
        let opening = (1, DialogId::NULL, 1);
        let holding = |path: &str| vec![(opening, vec![("folder".to_owned(), path.to_owned())])];
        for (automated, sent, given) in [
            (true, json!({"path": "/a/b c.svg"}), true),
            (true, json!({"params": [{"path": "file:///a/b%20c.svg"}]}), true),
            (true, json!({"path": "/a"}), false),
            (false, json!({"path": "/a/b c.svg"}), false),
        ] {
            let mut work = DialogWork::default();
            work.note_paths(holding("/a/b c.svg"), automated, &sent, false);
            assert_eq!(work.confines_answers(), given, "{automated}, {sent}");
        }
        let mut work = DialogWork::default();
        work.note_paths(holding("/mine"), false, &Value::Null, false);
        work.note_paths(holding("/theirs"), true, &Value::Null, false);
        assert!(work.confines_answers(), "automation wrote the path");
        work.note_paths(Vec::new(), false, &Value::Null, false);
        assert!(work.confines_answers(), "the dialog closed and its work is not done");
        // The person's path in one field is not the person's in another.
        let mut work = DialogWork::default();
        work.note_paths(holding("/mine"), false, &Value::Null, false);
        let both = ["folder", "destinationFolder"].map(|field| (field.to_owned(), "/mine".to_owned()));
        work.note_paths(vec![(opening, both.to_vec())], true, &Value::Null, false);
        assert!(work.confines_answers(), "automation wrote the person's path in another field");
    }

    /// Text that injected input typed stays automation's until its field has lost the focus, and one pass more. A click or a
    /// caret move in the field does not end it.
    #[test]
    fn typed_text_is_automations_until_its_field_loses_the_focus() {
        use egui::{Event, Id, Key, Modifiers, PointerButton, Pos2};
        let ctx = egui::Context::default();
        let mut typed = TypedText::default();
        let (field, next) = (Id::unique("field"), Id::unique("next"));
        // Whether text is pending after a pass that ends with the focus on `focus`.
        let mut pass = |event: Option<Event>, automated: bool, focus: Id| {
            let input = egui::RawInput { events: event.into_iter().collect(), ..Default::default() };
            ctx.run_ui(input, |ui| {
                ui.memory_mut(|memory| memory.request_focus(focus));
                typed.end_pass(ui.ctx(), automated);
            })
            .textures_delta
            .clear();
            typed.pending()
        };
        let text = |text: &str| Some(Event::Text(text.into()));
        let arrow = Event::Key { key: Key::ArrowLeft, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let click = Event::PointerButton { pos: Pos2::ZERO, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE };
        for (step, event, automated, focus, pending) in [
            ("the person types", text("/mine"), false, field, false),
            ("automation moves the caret", Some(arrow), true, field, false),
            ("automation types", text("/theirs"), true, field, true),
            ("the person clicks in the field", Some(click), false, field, true),
            ("and waits", None, false, field, true),
            ("the focus moves on", None, false, next, true),
            ("the field had a pass to commit", None, false, next, false),
        ] {
            assert_eq!(pass(event, automated, focus), pending, "{step}");
        }
    }

    #[test]
    fn a_dialog_with_a_given_path_confines_its_own_answer() {
        let given = (1, DialogId::NULL, 1);
        let other = (1, DialogId::NULL, 2);
        let source = (given, vec![("folder".to_owned(), "/given".to_owned())]);
        let mut work = DialogWork::default();
        work.note_paths(vec![source.clone(), (other, vec![])], true, &json!({"folder": "/given"}), false);

        for (held, confined) in [(vec![], true), (vec![other], false), (vec![given], true), (vec![given, other], true)] {
            work.note(held.clone(), false);
            assert_eq!(work.confines_answers(), confined, "held OKs: {held:?}");
        }
        work.note(vec![], false);
        work.note_paths(vec![source], false, &Value::Null, false);
        assert!(!work.confines_answers(), "the other dialog closed");
        work.note_paths(vec![], false, &Value::Null, false);
        assert!(work.confines_answers(), "the dialog with the given path also closed");
    }

    #[test]
    fn a_confined_pump_carries_a_given_path_to_a_new_dialog() {
        let source = ((1, DialogId::NULL, 1), vec![("folder".to_owned(), "/given".to_owned())]);
        let question = (1, DialogId::NULL, 2);
        for stays_open in [true, false] {
            for (carry, path, given) in [(true, "/given", true), (true, "/other", false), (false, "/given", false)] {
                let mut work = DialogWork::default();
                work.note_paths(vec![source.clone()], true, &json!({"folder": "/given"}), false);
                let field = ("__params".to_owned(), path.to_owned());
                let mut open = if stays_open { vec![source.clone()] } else { vec![] };
                open.push((question, vec![field.clone()]));
                work.note_paths(open, false, &Value::Null, carry);
                let marked = work.paths.iter().find(|d| d.opening == question).unwrap();
                assert_eq!(marked.given, if given { vec![field] } else { vec![] }, "{stays_open}, {carry}, {path}");
            }
        }
    }

    /// The paths of a dialog's fields are those of its file and folder fields, also inside a list or an object, and no
    /// empty one.
    #[test]
    fn the_paths_of_a_dialog_are_those_of_its_file_and_folder_fields() {
        let fields = json!({"folder": "/a", "name": "pack", "destinationFolder": "", "picks": ["/b", "/c"], "__params": {"path": "/d", "x": 1}});
        let named = |paths: &[(&str, &str)]| paths.iter().map(|(field, path)| (field.to_string(), path.to_string())).collect::<Vec<_>>();
        let mut paths = paths_in(Some(&fields));
        paths.sort();
        assert_eq!(paths, named(&[("__params", "/d"), ("folder", "/a"), ("picks", "/b"), ("picks", "/c")]));
        assert_eq!(paths_in(Some(&json!({"backgroundImage": "/a/tile.gif"}))), named(&[("backgroundImage", "/a/tile.gif")]));
        assert_eq!(paths_in(Some(&json!({"backgroundImage": "https://example.com/tile.gif"}))), named(&[]));
        assert_eq!(paths_in(None), named(&[]));
    }
}
