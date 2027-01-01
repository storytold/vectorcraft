//! macOS: Apple events from AppleScript and other programs ([`vectorcraft_ui_egui::apple_events`]
//! answers them).
//!
//! [`install`] registers a handler for each event with `NSAppleEventManager` when the app is about to
//! finish launching. AppKit calls it on the main thread between frames. The handler reads the event
//! into plain values, suspends it (`suspendCurrentAppleEvent`), queues it for the UI and wakes it. After
//! each frame's work [`answer`] fills in the replies the app gave and resumes their events, so a long
//! script never blocks the window and its sender waits for the result.
//!
//! The bundle names the dictionary (`OSAScriptingDefinition`) and turns scripting on
//! (`NSAppleScriptEnabled`) in its `Info.plist`. AppKit then has a handler of its own for each command in
//! the dictionary, set when the dictionary loads. It loads with the first event that has no handler, such
//! as AppleScript's `log`, and not when the app starts, as that takes about 100 ms. The handlers here are
//! set again before each event ([`before_event`]), so they replace AppKit's. Where the system does not
//! take that function, the dictionary loads when the app starts, before the handlers are set.
//!
//! Descriptors and suspended events have no safe API, hence the scoped `unsafe_code` allowance.
#![allow(unsafe_code)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{AnyThread, define_class, msg_send, sel};
use objc2_app_kit::NSApplicationWillFinishLaunchingNotification;
use objc2_core_foundation::{CFString, CFURL, CFURLPathStyle};
use objc2_core_services::{AEEventHandlerUPP, AEGetSpecialHandler, AEInstallSpecialHandler, AppleEvent, keyPreDispatch};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSAppleEventManagerSuspensionID, NSNotification, NSNotificationCenter, NSObjectProtocol,
    NSScriptSuiteRegistry, NSString, NSURL,
};
use vectorcraft_ui_egui::apple_events::{Desc, EVENTS, Event, EventError, EventReply, EventRequest, Specifier, code};

/// The deepest an event's lists and object specifiers may nest.
const MAX_DEPTH: usize = 16;
/// The most values one event may hold.
const MAX_VALUES: usize = 10_000;
/// The result of a call before an event that leaves the event to its handler (`errAEEventNotHandled`).
const NOT_HANDLED: i16 = -1708;

/// What the main thread keeps between events.
#[derive(Default)]
struct State {
    /// Kept here because the event manager does not retain its handlers.
    handler: Option<Retained<Handler>>,
    /// The function called before each event until [`before_event`] took its place, which calls it.
    earlier: AEEventHandlerUPP,
    queue: Option<Sender<EventRequest>>,
    /// The other end of `queue`, until the app takes it.
    requests: Option<Receiver<EventRequest>>,
    /// The suspended events, oldest first.
    waiting: Vec<(NSAppleEventManagerSuspensionID, Receiver<EventReply>)>,
    ui: Option<egui::Context>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

define_class!(
    /// The object `NSAppleEventManager` sends the events to.
    // SAFETY: `NSObject` has no subclassing requirements, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "VectorCraftAppleEventHandler"]
    struct Handler;

    // SAFETY: the handler inherits `NSObjectProtocol` from its superclass.
    unsafe impl NSObjectProtocol for Handler {}

    impl Handler {
        // SAFETY: the signature is the one `setEventHandler:andSelector:forEventClass:andEventID:` asks for.
        #[unsafe(method(handleEvent:withReplyEvent:))]
        fn handle_event(&self, event: &NSAppleEventDescriptor, reply: &NSAppleEventDescriptor) {
            receive(event, reply);
        }
    }
);

/// Answers Apple events from now on. Call on the main thread before the event loop runs.
pub fn install() {
    let block = RcBlock::new(|_: NonNull<NSNotification>| register());
    // SAFETY: the name is AppKit's notification constant; no object or queue filter, so the block runs
    // on the posting thread (AppKit posts it on the main thread). The notification center keeps the
    // registration (and the block) for the life of the app.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &block,
        );
    }
}

/// Sets the handler of each event, and has them set again before each event. A second call does nothing.
fn register() {
    if STATE.with_borrow(|state| state.handler.is_some()) {
        return;
    }
    // SAFETY: `NSObject`'s `init` takes no arguments and returns the object.
    let handler: Retained<Handler> = unsafe { msg_send![Handler::alloc(), init] };
    let mut earlier: AEEventHandlerUPP = None;
    // SAFETY: `earlier` is valid for the write. It stays `None` when no function is installed.
    unsafe { AEGetSpecialHandler(keyPreDispatch, &raw mut earlier, false) };
    STATE.with_borrow_mut(|state| {
        state.handler = Some(handler);
        state.earlier = earlier;
    });
    // SAFETY: `before_event` has the signature the Apple Event Manager calls and lives as long as the app.
    if unsafe { AEInstallSpecialHandler(keyPreDispatch, Some(before_event), false) } != 0 {
        // With the dictionary loaded, no later event brings AppKit's handlers.
        NSScriptSuiteRegistry::sharedScriptSuiteRegistry();
    }
    set_handlers();
    // Events sent while the window is being made wait for the app in the queue.
    ensure_queue();
}

/// Makes the handler here the one of each event in [`EVENTS`].
fn set_handlers() {
    let Some(handler) = STATE.with_borrow(|state| state.handler.clone()) else { return };
    let manager = NSAppleEventManager::sharedAppleEventManager();
    for (class, id) in EVENTS {
        // SAFETY: the handler implements the selector with the signature the manager calls, and
        // `STATE` keeps it alive for the life of the app.
        unsafe { manager.setEventHandler_andSelector_forEventClass_andEventID(&handler, sel!(handleEvent:withReplyEvent:), class, id) };
    }
}

/// The Apple Event Manager calls this on the main thread before it looks up the handler of an event.
/// The event before it may have loaded the dictionary, whose handlers replaced the ones set here.
unsafe extern "C-unwind" fn before_event(event: *const AppleEvent, reply: *mut AppleEvent, context: *mut c_void) -> i16 {
    let earlier = STATE.with_borrow(|state| state.earlier);
    // SAFETY: `earlier` was installed for the same call, whose arguments these are.
    let result = earlier.map_or(NOT_HANDLED, |earlier| unsafe { earlier(event, reply, context) });
    set_handlers();
    result
}

/// Makes the queue if there is none.
fn ensure_queue() {
    STATE.with_borrow_mut(|state| {
        if state.queue.is_none() {
            let (queue, requests) = channel();
            state.queue = Some(queue);
            state.requests = Some(requests);
        }
    });
}

/// The events for the app to answer, whose arrival wakes `ctx`. A second window (the app starting again
/// after a graphics failure) gets those that arrive from then on.
pub fn requests(ctx: &egui::Context) -> Receiver<EventRequest> {
    ensure_queue();
    STATE.with_borrow_mut(|state| {
        state.ui = Some(ctx.clone());
        state.requests.take().unwrap_or_else(|| {
            let (queue, requests) = channel();
            state.queue = Some(queue);
            requests
        })
    })
}

/// Queues `event` and suspends it, or fills in `reply` at once when it cannot be read. Never panics: it
/// runs inside AppKit.
fn receive(event: &NSAppleEventDescriptor, reply: &NSAppleEventDescriptor) {
    let queued = read_event(event).and_then(|event| {
        let (sender, answer) = channel();
        let request = EventRequest::new(event, sender);
        let queue = STATE.with_borrow(|state| state.queue.clone());
        let sent = queue.is_some_and(|queue| queue.send(request).is_ok());
        if sent { Ok(answer) } else { Err(EventError::failed("VectorCraft is closing.")) }
    });
    match queued {
        Ok(answer) => {
            let suspended = NSAppleEventManager::sharedAppleEventManager().suspendCurrentAppleEvent();
            STATE.with_borrow_mut(|state| {
                state.waiting.push((suspended, answer));
                if let Some(ctx) = &state.ui {
                    ctx.request_repaint();
                }
            });
        }
        Err(e) => fill(reply, &Err(e)),
    }
}

/// Sends the replies the app gave since the last call. Call on the main thread after each frame's work.
pub fn answer() {
    let mut ready = Vec::new();
    STATE.with_borrow_mut(|state| {
        state.waiting.retain(|(suspended, answer)| match answer.try_recv() {
            Ok(reply) => {
                ready.push((*suspended, reply));
                false
            }
            Err(TryRecvError::Empty) => true,
            // The app dropped the event unanswered: its window closed.
            Err(TryRecvError::Disconnected) => {
                ready.push((*suspended, Err(EventError::failed("VectorCraft is closing."))));
                false
            }
        });
    });
    // Outside the borrow: resuming may deliver the next event.
    let manager = NSAppleEventManager::sharedAppleEventManager();
    for (suspended, reply) in ready.iter().filter(|(suspended, _)| !suspended.is_null()) {
        // SAFETY: the id is one `suspendCurrentAppleEvent` returned on this thread, and it left
        // `waiting` above, so it is resumed once and not used after.
        unsafe {
            fill(&manager.replyAppleEventForSuspensionID(*suspended), reply);
            manager.resumeWithSuspensionID(*suspended);
        }
    }
}

/// Reads `event`'s parameters and its `tell` block's object.
fn read_event(event: &NSAppleEventDescriptor) -> Result<Event, EventError> {
    let mut left = MAX_VALUES;
    let mut params = Vec::new();
    // The items of an event are its parameters, without its attributes. All are read, so the command can
    // refuse one it does not take.
    for i in 1..=event.numberOfItems() {
        // A null parameter is one the command leaves out; `missing value` is one it gives.
        if let Some(value) = event.descriptorAtIndex(i).filter(|value| value.descriptorType() != code(b"null")) {
            params.push((event.keywordForDescriptorAtIndex(i), read(&value, 0, &mut left)?));
        }
    }
    let subject = event.attributeDescriptorForKeyword(code(b"subj")).map_or(Ok(Desc::Missing), |s| read(&s, 0, &mut left))?;
    Ok(Event { class: event.eventClass(), id: event.eventID(), params, subject })
}

/// `desc` as a plain value, `depth` lists and specifiers deep; `left` counts down the values the event
/// may still hold.
fn read(desc: &NSAppleEventDescriptor, depth: usize, left: &mut usize) -> Result<Desc, EventError> {
    if depth > MAX_DEPTH || *left == 0 {
        return Err(EventError::wrong_type("The command holds too many values."));
    }
    *left -= 1;
    let kind = desc.descriptorType();
    let stored_code = || <[u8; 4]>::try_from(desc.data().to_vec()).map(u32::from_ne_bytes);
    Ok(match &kind.to_be_bytes() {
        b"null" => Desc::Missing,
        b"utxt" | b"TEXT" | b"utf8" | b"ut16" => desc.stringValue().map_or(Desc::Other(kind), |s| Desc::Text(s.to_string())),
        b"long" | b"shor" => Desc::Int(desc.int32Value()),
        b"bool" | b"true" | b"fals" => Desc::Bool(desc.booleanValue() != 0),
        b"type" | b"enum" | b"abso" | b"prop" => match stored_code() {
            Ok(value) if value == code(b"msng") => Desc::Missing,
            Ok(value) => Desc::Code(value),
            Err(_) => Desc::Other(kind),
        },
        b"furl" | b"alis" | b"bmrk" => {
            desc.fileURLValue().filter(|url| url.isFileURL()).and_then(|url| url.to_file_path()).map_or(Desc::Other(kind), Desc::File)
        }
        b"list" => {
            let mut items = Vec::new();
            for i in 1..=desc.numberOfItems() {
                let Some(item) = desc.descriptorAtIndex(i) else { break };
                items.push(read(&item, depth + 1, left)?);
            }
            Desc::List(items)
        }
        b"obj " => {
            let mut field = |key: &[u8; 4]| desc.descriptorForKeyword(code(key)).map(|d| read(&d, depth + 1, left)).transpose();
            let (want, form, key, from) = (field(b"want")?, field(b"form")?, field(b"seld")?, field(b"from")?);
            match (want, form, key) {
                (Some(Desc::Code(want)), Some(Desc::Code(form)), Some(key)) => {
                    if let (true, Desc::Text(name)) = (form == code(b"name"), &key) {
                        let path = match &want.to_be_bytes() {
                            b"file" | b"alis" | b"furl" => colon_path(name),
                            // `POSIX file p`, where `p` is a variable or an expression.
                            b"psxf" => Some(PathBuf::from(name)).filter(|path| path.is_absolute()),
                            _ => None,
                        };
                        if let Some(path) = path {
                            return Ok(Desc::File(path));
                        }
                    }
                    Desc::Object(Box::new(Specifier { want, form, key, from: from.unwrap_or(Desc::Missing) }))
                }
                _ => Desc::Other(kind),
            }
        }
        _ => Desc::Other(kind),
    })
}

/// The colon-separated paths of AppleScript's `file` objects. The system deprecates the style and has no
/// other reader of it.
#[allow(deprecated)]
const COLON_PATHS: CFURLPathStyle = CFURLPathStyle::CFURLHFSPathStyle;

/// The path that AppleScript's `file "Disk:Folder:art.svg"` names; none for a name without a disk.
fn colon_path(name: &str) -> Option<PathBuf> {
    if name.starts_with([':', '/']) || !name.contains(':') {
        return None;
    }
    let url = CFURL::with_file_system_path(None, Some(&CFString::from_str(name)), COLON_PATHS, false)?;
    url.to_file_path().filter(|path| path.is_absolute())
}

/// Puts `answer` into the event's `reply`. The sender of an event that wants no reply gets none.
fn fill(reply: &NSAppleEventDescriptor, answer: &EventReply) {
    if reply.descriptorType() == code(b"null") {
        return;
    }
    match answer {
        Ok(None) => {}
        Ok(Some(value)) => reply.setParamDescriptor_forKeyword(&write(value), code(b"----")),
        Err(e) => {
            reply.setParamDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithInt32(e.number), code(b"errn"));
            reply.setParamDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(&e.message)), code(b"errs"));
        }
    }
}

/// `value` as a descriptor.
fn write(value: &Desc) -> Retained<NSAppleEventDescriptor> {
    match value {
        Desc::Missing | Desc::Other(_) => NSAppleEventDescriptor::descriptorWithTypeCode(code(b"msng")),
        Desc::Text(text) => NSAppleEventDescriptor::descriptorWithString(&NSString::from_str(text)),
        Desc::Int(n) => NSAppleEventDescriptor::descriptorWithInt32(*n),
        Desc::Bool(b) => NSAppleEventDescriptor::descriptorWithBoolean((*b).into()),
        Desc::Code(value) => NSAppleEventDescriptor::descriptorWithTypeCode(*value),
        Desc::File(path) => match NSURL::from_file_path(path) {
            Some(url) => NSAppleEventDescriptor::descriptorWithFileURL(&url),
            None => NSAppleEventDescriptor::descriptorWithTypeCode(code(b"msng")),
        },
        Desc::List(items) => {
            let list = NSAppleEventDescriptor::listDescriptor();
            // Index 0 adds the item at the end.
            items.iter().for_each(|item| list.insertDescriptor_atIndex(&write(item), 0));
            list
        }
        Desc::Object(specifier) => {
            let record = NSAppleEventDescriptor::recordDescriptor();
            let from = match &specifier.from {
                // The application holds the object.
                Desc::Missing => NSAppleEventDescriptor::nullDescriptor(),
                from => write(from),
            };
            record.setDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithTypeCode(specifier.want), code(b"want"));
            record.setDescriptor_forKeyword(&NSAppleEventDescriptor::descriptorWithEnumCode(specifier.form), code(b"form"));
            record.setDescriptor_forKeyword(&write(&specifier.key), code(b"seld"));
            record.setDescriptor_forKeyword(&from, code(b"from"));
            record.coerceToDescriptorType(code(b"obj ")).unwrap_or(record)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use objc2_foundation::NSData;

    use super::*;

    fn read_whole(desc: &NSAppleEventDescriptor) -> Result<Desc, EventError> {
        read(desc, 0, &mut MAX_VALUES.clone())
    }

    fn object(want: &[u8; 4], form: &[u8; 4], key: Desc, from: Desc) -> Desc {
        Desc::Object(Box::new(Specifier { want: code(want), form: code(form), key, from }))
    }

    /// A command as the system delivers it, with its parameters flattened and read back.
    fn sent(params: &[(&[u8; 4], Desc)]) -> Retained<NSAppleEventDescriptor> {
        let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
            code(b"core"),
            code(b"clos"),
            Some(&NSAppleEventDescriptor::currentProcessDescriptor()),
            -1,
            0,
        );
        for (key, value) in params {
            event.setParamDescriptor_forKeyword(&write(value), code(key));
        }
        let data = NSData::from_vec(event.data().to_vec());
        NSAppleEventDescriptor::descriptorWithDescriptorType_data(event.descriptorType(), Some(&data)).unwrap()
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_commands_parameters_arrive_as_the_values_the_app_reads() {
        let document = object(b"docu", b"indx", Desc::Int(2), Desc::Missing);
        let name = object(b"prop", b"prop", Desc::Code(code(b"pnam")), document.clone());
        let file = Desc::File("/tmp/a b.svg".into());
        let event = sent(&[
            (b"----", Desc::List(vec![document.clone(), name.clone(), Desc::Bool(true), Desc::Text("é".into())])),
            (b"savo", Desc::Code(code(b"yes "))),
            (b"kfil", file.clone()),
            (b"kfli", Desc::Int(1)),
        ]);
        event.setAttributeDescriptor_forKeyword(&write(&document), code(b"subj"));
        let read = read_event(&event).unwrap();
        assert_eq!((read.class, read.id), (code(b"core"), code(b"clos")));
        assert_eq!(read.subject, document);
        let param = |key: &[u8; 4]| read.params.iter().find(|(k, _)| *k == code(key)).map(|(_, v)| v.clone());
        assert_eq!(param(b"----"), Some(Desc::List(vec![document, name, Desc::Bool(true), Desc::Text("é".into())])));
        assert_eq!(param(b"savo"), Some(Desc::Code(code(b"yes "))));
        assert_eq!(param(b"kfil"), Some(file));
        assert_eq!(param(b"kfli"), Some(Desc::Int(1)), "a parameter no command takes");
        assert_eq!(param(b"subj"), None, "an attribute is no parameter");
        assert_eq!(read.params.len(), 4);
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn missing_value_and_types_the_app_does_not_take_are_told_apart() {
        assert_eq!(read_whole(&write(&Desc::Missing)).unwrap(), Desc::Missing);
        assert_eq!(read_whole(&NSAppleEventDescriptor::nullDescriptor()).unwrap(), Desc::Missing);
        assert_eq!(read_whole(&NSAppleEventDescriptor::descriptorWithDouble(1.5)).unwrap(), Desc::Other(code(b"doub")));
        assert_eq!(read_whole(&NSAppleEventDescriptor::recordDescriptor()).unwrap(), Desc::Other(code(b"reco")));
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_parameter_that_is_missing_value_is_given_and_a_null_one_is_left_out() {
        let event = sent(&[(b"kfil", Desc::Missing)]);
        event.setParamDescriptor_forKeyword(&NSAppleEventDescriptor::nullDescriptor(), code(b"----"));
        assert_eq!(read_event(&event).unwrap().params, [(code(b"kfil"), Desc::Missing)]);
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_file_named_by_its_disk_and_folders_is_that_file() {
        let read_file = |name: &str| read_whole(&write(&object(b"file", b"name", Desc::Text(name.into()), Desc::Missing))).unwrap();
        // The startup disk has the name the system gives it here.
        let art = PathBuf::from("/Users/me/Art/a b:c.svg");
        let name = CFURL::from_file_path(&art).unwrap().file_system_path(COLON_PATHS).unwrap().to_string();
        assert!(name.ends_with(":Users:me:Art:a b/c.svg"), "{name}");
        assert_eq!(read_file(&name), Desc::File(art));
        for name in ["a.svg", ":a.svg", "/tmp/a.svg", "/tmp/a:b.svg"] {
            assert_eq!(read_file(name), object(b"file", b"name", Desc::Text(name.into()), Desc::Missing));
        }
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_posix_file_whose_path_is_computed_is_that_file() {
        let read_file = |path: &str| read_whole(&write(&object(b"psxf", b"name", Desc::Text(path.into()), Desc::Missing))).unwrap();
        assert_eq!(read_file("/tmp/a b.svg"), Desc::File("/tmp/a b.svg".into()));
        assert_eq!(read_file("b.svg"), object(b"psxf", b"name", Desc::Text("b.svg".into()), Desc::Missing));
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn an_event_nested_or_filled_past_the_limits_is_refused() {
        let nested = |levels: usize| (0..levels).fold(Desc::Int(1), |inner, _| Desc::List(vec![inner]));
        assert_eq!(read_whole(&write(&nested(MAX_DEPTH))).unwrap(), nested(MAX_DEPTH));
        assert_eq!(read_whole(&write(&nested(MAX_DEPTH + 1))).unwrap_err().number, -1700);
        let full = |items: usize| write(&Desc::List(vec![Desc::Int(1); items]));
        assert!(read_whole(&full(MAX_VALUES - 1)).is_ok());
        assert_eq!(read_whole(&full(MAX_VALUES)).unwrap_err().number, -1700);
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn a_reply_holds_the_value_or_the_error() {
        let reply = sent(&[]);
        fill(&reply, &Ok(Some(object(b"docu", b"ID  ", Desc::Int(7), Desc::Missing))));
        let value = reply.paramDescriptorForKeyword(code(b"----")).unwrap();
        assert_eq!(read_whole(&value).unwrap(), object(b"docu", b"ID  ", Desc::Int(7), Desc::Missing));
        assert!(reply.paramDescriptorForKeyword(code(b"errn")).is_none());

        let reply = sent(&[]);
        fill(&reply, &Err(EventError::failed("no")));
        assert_eq!(reply.paramDescriptorForKeyword(code(b"errn")).unwrap().int32Value(), -10000);
        assert_eq!(reply.paramDescriptorForKeyword(code(b"errs")).unwrap().stringValue().unwrap().to_string(), "no");
        assert!(reply.paramDescriptorForKeyword(code(b"----")).is_none());

        // An event sent without waiting for a reply comes with a null one.
        let none = NSAppleEventDescriptor::nullDescriptor();
        fill(&none, &Ok(Some(Desc::Int(1))));
        assert_eq!(none.descriptorType(), code(b"null"));
    }

    /// The app's answer to a command, after the frames that a script it starts takes.
    fn answered(app: &mut vectorcraft_ui_egui::VectorcraftApp, ctx: &egui::Context, id: &[u8; 8], params: &[(&[u8; 4], Desc)]) -> EventReply {
        let command = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
            u32::from_be_bytes([id[0], id[1], id[2], id[3]]),
            u32::from_be_bytes([id[4], id[5], id[6], id[7]]),
            Some(&NSAppleEventDescriptor::currentProcessDescriptor()),
            -1,
            0,
        );
        for (key, value) in params {
            command.setParamDescriptor_forKeyword(&write(value), code(key));
        }
        receive(&command, &sent(&[]));
        let (_, answer) = STATE.with_borrow_mut(|state| state.waiting.pop()).unwrap();
        for _ in 0..1000 {
            app.tick(ctx);
            if let Ok(reply) = answer.try_recv() {
                return reply;
            }
        }
        panic!("no answer after 1000 frames");
    }

    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn commands_open_script_export_and_close_a_document() {
        use vectorcraft_ui_egui::{Services, VectorcraftApp};
        let folder = tempfile::tempdir().unwrap();
        let art = folder.path().join("a.svg");
        std::fs::write(&art, r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="20" height="10"/></svg>"#).unwrap();
        let services = Services {
            read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))),
            write: Some(Box::new(|p: &str, bytes: &[u8]| std::fs::write(p, bytes).map_err(|e| e.to_string()))),
            ..Default::default()
        };
        let (_control, control_requests) = channel();
        let ctx = egui::Context::default();
        let mut app =
            VectorcraftApp::new(vectorcraft_engine::Session::new(), services).with_control(control_requests).with_apple_events(requests(&ctx));
        let mut run = |id: &[u8; 8], params: &[(&[u8; 4], Desc)]| answered(&mut app, &ctx, id, params);

        let document = run(b"VCftopen", &[(b"----", Desc::File(art.clone()))]).unwrap().unwrap();
        let property = |name: &[u8; 4]| object(b"prop", b"prop", Desc::Code(code(name)), document.clone());
        assert_eq!(run(b"coregetd", &[(b"----", property(b"pnam"))]), Ok(Some(Desc::Text("a.svg".into()))));
        assert_eq!(run(b"coregetd", &[(b"----", property(b"file"))]), Ok(Some(Desc::File(art.clone()))));

        let draw = "vc.run('shape.rectangle', {x: 0, y: 0, width: 5, height: 5}); vc.log('drawn');";
        assert_eq!(run(b"miscdosc", &[(b"----", Desc::Text(draw.into()))]), Ok(Some(Desc::Text("drawn".into()))));
        assert_eq!(run(b"coregetd", &[(b"----", property(b"imod"))]), Ok(Some(Desc::Bool(true))));

        let copy = folder.path().join("copy.pdf");
        assert_eq!(run(b"VCftexpo", &[(b"----", document.clone()), (b"kfil", Desc::File(copy.clone()))]), Ok(None));
        assert!(std::fs::read(&copy).unwrap().starts_with(b"%PDF"));

        assert_eq!(run(b"coreclos", &[(b"----", document.clone())]).unwrap_err().number, -10000, "it has unsaved changes");
        assert_eq!(run(b"coreclos", &[(b"----", document.clone()), (b"savo", Desc::Code(code(b"no  ")))]), Ok(None));
        assert_eq!(run(b"coredoex", &[(b"----", document.clone())]), Ok(Some(Desc::Bool(false))));

        // A text file, which the window asks about, opens too, and Save keeps another program's version.
        let notes = folder.path().join("notes.txt");
        std::fs::write(&notes, "One line").unwrap();
        let document = run(b"VCftopen", &[(b"----", Desc::File(notes))]).unwrap().unwrap();
        let saved = folder.path().join("saved.svg");
        assert_eq!(run(b"coresave", &[(b"----", document.clone()), (b"kfil", Desc::File(saved.clone()))]), Ok(None));
        // The same contents as a new file, as a sync folder leaves them, are no change.
        let synced = folder.path().join("synced");
        std::fs::copy(&saved, &synced).unwrap();
        std::fs::rename(&synced, &saved).unwrap();
        assert_eq!(run(b"miscdosc", &[(b"----", Desc::Text(draw.into()))]), Ok(Some(Desc::Text("drawn".into()))));
        assert_eq!(run(b"coresave", &[(b"----", document.clone())]), Ok(None));
        std::fs::write(&saved, "another program's version").unwrap();
        std::fs::create_dir(folder.path().join("sub")).unwrap();
        let respelled = (b"kfil", Desc::File(folder.path().join("sub/../saved.svg")));
        for file in [None, Some(respelled)] {
            let params = [Some((b"----", document.clone())), file];
            let error = run(b"coresave", &params.into_iter().flatten().collect::<Vec<_>>()).unwrap_err();
            assert!(error.message.contains("another program changed the file"), "{error:?}");
        }
        assert_eq!(run(b"coresave", &[(b"----", document), (b"kfil", Desc::Missing)]).unwrap_err().number, -1700);
        assert_eq!(std::fs::read_to_string(&saved).unwrap(), "another program's version");
    }

    /// The dictionary loads from the bundle of the running program, so the test runs itself again from one.
    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn the_apps_handlers_stay_when_the_bundles_dictionary_loads() {
        const IN_BUNDLE: &str = "VECTORCRAFT_TEST_SCRIPTED_BUNDLE";
        if std::env::var_os(IN_BUNDLE).is_none() {
            let folder = tempfile::tempdir().unwrap();
            let contents = folder.path().join("Scripted.app/Contents");
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::create_dir_all(contents.join("Resources")).unwrap();
            std::fs::write(contents.join("Info.plist"), include_str!("../../../packaging/macos/Info.plist.in")).unwrap();
            std::fs::write(contents.join("Resources/VectorCraft.sdef"), vectorcraft_ui_egui::apple_events::DICTIONARY).unwrap();
            let program = contents.join("MacOS/VectorCraft");
            std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
            let name = "mac_apple_events::tests::the_apps_handlers_stay_when_the_bundles_dictionary_loads";
            let output = std::process::Command::new(program).args(["--exact", name]).env(IN_BUNDLE, "1").output().unwrap();
            let shown = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && shown.contains("1 passed"), "{shown}{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        static EARLIER: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C-unwind" fn earlier(_: *const AppleEvent, _: *mut AppleEvent, _: *mut c_void) -> i16 {
            EARLIER.fetch_add(1, Ordering::Relaxed);
            NOT_HANDLED
        }
        // SAFETY: `earlier` has the signature the Apple Event Manager calls.
        assert_eq!(unsafe { AEInstallSpecialHandler(keyPreDispatch, Some(earlier), false) }, 0);
        register();
        register();
        // As AppKit does for the first event that has no handler.
        NSScriptSuiteRegistry::sharedScriptSuiteRegistry();
        // An event that `receive` refuses at once, so no window has to answer it.
        let too_deep = (0..=MAX_DEPTH).fold(Desc::Int(1), |inner, _| Desc::List(vec![inner]));
        let event = sent(&[(b"----", too_deep)]);
        let error_of = |reply: &NSAppleEventDescriptor| {
            reply.paramDescriptorForKeyword(code(b"errs")).and_then(|text| text.stringValue()).map(|text| text.to_string())
        };
        // This way past `before_event` finds AppKit's handler: the dictionary loaded just now, not in `register`.
        let reply = sent(&[]);
        let (raw_event, raw_reply) = (NonNull::new(event.aeDesc().cast_mut()).unwrap(), NonNull::new(reply.aeDesc().cast_mut()).unwrap());
        // SAFETY: both point at the events of the descriptors above, which outlive the call; handlers take no context.
        let status = unsafe {
            NSAppleEventManager::sharedAppleEventManager().dispatchRawAppleEvent_withRawReply_handlerRefCon(
                raw_event,
                raw_reply,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(status, 0, "a handler ran");
        assert_ne!(error_of(&reply).as_deref(), Some("The command holds too many values."));
        const WAIT_FOR_REPLY: usize = 3;
        let no_error: *mut *mut NSObject = std::ptr::null_mut();
        // SAFETY: the argument types are the method's: `NSUInteger` options, seconds and an optional error pointer.
        let reply: Option<Retained<NSAppleEventDescriptor>> =
            unsafe { msg_send![&event, sendEventWithOptions: WAIT_FOR_REPLY, timeout: 10.0_f64, error: no_error] };
        assert_eq!(error_of(&reply.unwrap()).as_deref(), Some("The command holds too many values."));
        assert_eq!(EARLIER.load(Ordering::Relaxed), 1, "the function installed before is called too");
    }

    // Through the event manager itself, in this process: the event is suspended until the app answers.
    // test-lint: allow never-run macOS only; CI runs tests on Linux and FreeBSD
    #[test]
    fn events_queue_until_the_app_answers() {
        let requests = requests(&egui::Context::default());
        let reply = sent(&[]);
        receive(&sent(&[(b"----", Desc::Int(3))]), &reply);
        let request = requests.try_recv().unwrap();
        assert_eq!(request.event.params, [(code(b"----"), Desc::Int(3))]);
        answer();
        assert_eq!(STATE.with_borrow(|s| s.waiting.len()), 1, "not answered yet");
        request.reply.send(Ok(None)).unwrap();
        answer();
        assert_eq!(STATE.with_borrow(|s| s.waiting.len()), 0);

        // With the app gone, the event fails at once.
        drop(requests);
        receive(&sent(&[]), &reply);
        assert_eq!(reply.paramDescriptorForKeyword(code(b"errn")).unwrap().int32Value(), -10000);
    }
}
