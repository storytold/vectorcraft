//! Handlers and listeners that wait for the host: the run goes on in the handler with the answer,
//! then with the rest of the event, and what a failed or ended handler leaves behind.

use super::*;

/// Defines `ask(text)`, which waits for its answer where the run can wait and throws elsewhere.
/// → the texts it was given.
fn with_ask(r: &mut Realm) -> Rc<RefCell<Vec<String>>> {
    let asked: Rc<RefCell<Vec<String>>> = Rc::default();
    let (texts, can_wait) = (asked.clone(), r.wait_flag());
    let ask: HostFunction = Rc::new(move |args| {
        if !can_wait.get() {
            return Err(HostError::Error("cannot wait here".into()));
        }
        if let Some(Data::String(text)) = args.first() {
            texts.borrow_mut().push(text.clone());
        }
        Err(HostError::Wait)
    });
    r.define_host_function("ask", vec![Arg::Text], ask).unwrap();
    asked
}

/// Advances the run until it waits (`None`) or ends.
fn go(r: &mut Realm) -> Option<Result<JsValue, RunError>> {
    for _ in 0..1_000 {
        match r.advance(1_000) {
            Ok(Progress::Paused) if r.waits() => return None,
            Ok(Progress::Paused) => {}
            Ok(Progress::Done(v)) => return Some(Ok(v)),
            Err(e) => return Some(Err(e)),
        }
    }
    panic!("the run neither ended nor waited");
}

/// Starts the run that takes the palette's next event.
fn take(r: &mut Realm) {
    r.start(&format!("this['{}']();", scriptui::PALETTE_EVENT_GLOBAL)).unwrap();
}

fn text(s: &str) -> Data {
    Data::String(s.into())
}

/// Gives each waiting `ask` the numbers from 1 on, collecting garbage at each wait.
fn answer_each(r: &mut Realm, asks: usize) {
    for n in 1..=asks {
        assert!(go(r).is_none(), "ask {n} waits");
        r.collect_garbage();
        r.answer(Data::Number(n as f64)).unwrap();
    }
}

/// Listeners in each phase of a click on `b`, which `g` holds and `w` holds in turn. Each asks, then
/// reads its event again.
const PHASES: &str = "var log = []; \
    function hear(name) { return function (e) { var n = ask(name); log.push(name + n + ':' + e.type + e.eventPhase); }; } \
    w.addEventListener('click', hear('window'), true); g.addEventListener('click', hear('capture'), true); \
    b.onClick = function () { log.push('onClick' + ask('onClick') + ':' + (this === b)); }; \
    b.addEventListener('click', hear('target')); b.addEventListener('click', hear('second')); \
    g.addEventListener('click', hear('bubble')); w.addEventListener('click', hear('top'));";
const PHASES_LOG: &str = "window1:click1,capture2:click1,onClick3:true,target4:click2,second5:click2,bubble6:click3,top7:click3";

#[test]
fn a_palette_s_handler_and_listeners_each_wait_in_their_order() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(2))]);
    with_ask(&mut r);
    r.run(&format!("var w = new Window('palette'); var g = w.add('group'); var b = g.add('button', undefined, 'Go'); {PHASES} w.show();")).unwrap();
    take(&mut r);
    answer_each(&mut r, 7);
    assert_eq!(go(&mut r).expect("the event ends").unwrap(), JsValue::Undefined);
    assert_eq!(r.run("log.join()").unwrap(), JsValue::String(PHASES_LOG.into()));
}

#[test]
fn a_dialog_s_handler_and_listeners_each_wait_in_their_order() {
    let (mut r, seen, _) = realm(Vec::new());
    with_ask(&mut r);
    r.start(&format!(
        "var w = new Window('dialog'); var g = w.add('group'); var b = g.add('button', undefined, 'OK'); {PHASES} [w.show(), log.join()].join('|')"
    ))
    .unwrap();
    assert!(go(&mut r).is_none(), "the dialog waits for the person");
    r.answer(click(2)).unwrap();
    answer_each(&mut r, 7);
    assert!(go(&mut r).is_none(), "the dialog waits again, since the click was handled");
    r.answer(close()).unwrap();
    assert_eq!(go(&mut r).expect("show ends").unwrap(), JsValue::String(format!("0|{PHASES_LOG}")));
    assert_eq!(seen.borrow().ends, vec![(0.0, true)]);
}

#[test]
fn a_listener_that_stops_the_event_after_a_wait_keeps_the_rest_from_running() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(2))]);
    let asked = with_ask(&mut r);
    r.run(
        "var w = new Window('palette'); var g = w.add('group'); var b = g.add('button', undefined, 'Go'); var log = []; \
         g.addEventListener('click', function (e) { ask('capture'); e.stopPropagation(); }, true); \
         b.onClick = function () { ask('onClick'); log.push('clicked'); }; w.show();",
    )
    .unwrap();
    take(&mut r);
    assert!(go(&mut r).is_none());
    r.answer(Data::Null).unwrap();
    assert_eq!(go(&mut r).expect("the event ends").unwrap(), JsValue::Undefined);
    assert_eq!(*asked.borrow(), ["capture"]);
    assert_eq!(r.run("log.length").unwrap(), JsValue::Number(0.0));
}

#[test]
fn on_changing_and_on_change_both_wait() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, change(1, text("typed")))]);
    let asked = with_ask(&mut r);
    r.run(
        "var w = new Window('palette'); var e = w.add('edittext', undefined, ''); \
         e.onChanging = function () { ask('changing ' + e.text); }; e.onChange = function () { ask('change ' + e.text); }; w.show();",
    )
    .unwrap();
    take(&mut r);
    answer_each(&mut r, 2);
    assert_eq!(go(&mut r).expect("the event ends").unwrap(), JsValue::Undefined);
    assert_eq!(*asked.borrow(), ["changing typed", "change typed"]);
}

#[test]
fn a_dialog_s_on_show_and_on_close_wait_and_on_close_decides_with_the_answer() {
    let (mut r, seen, _) = realm(Vec::new());
    let asked = with_ask(&mut r);
    r.start(
        "var w = new Window('dialog'); w.add('edittext', undefined, ''); w.onShow = function () { ask('show'); }; \
         w.onClose = function () { return ask('close?'); }; w.show()",
    )
    .unwrap();
    assert!(go(&mut r).is_none());
    r.answer(Data::Null).unwrap();
    for (n, allowed) in [(1, false), (2, true)] {
        assert!(go(&mut r).is_none(), "the dialog waits for the person");
        r.answer(close()).unwrap();
        assert!(go(&mut r).is_none(), "onClose waits");
        assert_eq!(asked.borrow().len(), 1 + n);
        assert_eq!(seen.borrow().ends, [], "the dialog is open while onClose asks");
        r.answer(Data::Bool(allowed)).unwrap();
    }
    assert_eq!(go(&mut r).expect("show ends").unwrap(), JsValue::Number(0.0));
    assert_eq!(seen.borrow().ends, vec![(0.0, true)]);
}

#[test]
fn a_palette_s_on_show_and_a_close_a_script_calls_wait() {
    let (mut r, calls) = palette_realm(Vec::new());
    with_ask(&mut r);
    r.start(
        "var p = new Window('palette'); p.add('button', undefined, 'Go'); var log = []; p.onShow = function () { log.push(ask('show')); }; \
         p.onClose = function () { p.close(); return ask('close?'); }; p.show(); log.push('shown'); \
         p.close(); log.push(p.visible); p.close(); log.push(p.visible); log.join()",
    )
    .unwrap();
    for (closes, answer) in [text("hi"), Data::Bool(false), Data::Bool(true)].into_iter().enumerate() {
        assert!(go(&mut r).is_none(), "wait {closes}");
        assert_eq!(count(&calls, "paletteClose"), 0, "the palette is open until its onClose allows the close");
        r.answer(answer).unwrap();
    }
    assert_eq!(go(&mut r).expect("the run ends").unwrap(), JsValue::String("hi,shown,true,false".into()));
    assert_eq!(count(&calls, "paletteClose"), 1);
}

#[test]
fn notify_goes_on_after_its_handler_waited() {
    let (mut r, _, _) = realm(Vec::new());
    with_ask(&mut r);
    r.start(
        "var b = new Window('dialog').add('checkbox', undefined, 'Go'); var log = []; \
         b.onClick = function () { log.push(ask('go?')); }; b.addEventListener('click', function () { log.push(b.value); }); \
         log.push(b.notify()); log.join()",
    )
    .unwrap();
    assert!(go(&mut r).is_none());
    r.answer(text("yes")).unwrap();
    assert_eq!(go(&mut r).expect("the run ends").unwrap(), JsValue::String("yes,true,".into()));
}

#[test]
fn a_host_function_that_is_the_handler_itself_waits() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(1)), palette_event(1.0, click(1))]);
    let asked = with_ask(&mut r);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var heard = 0; b.onClick = ask.bind(null, 'bound'); \
         b.addEventListener('click', function () { heard++; }); p.show();",
    )
    .unwrap();
    for heard in [1.0, 2.0] {
        take(&mut r);
        assert!(go(&mut r).is_none());
        r.answer(Data::Null).unwrap();
        assert_eq!(go(&mut r).expect("the event ends").unwrap(), JsValue::Undefined);
        assert_eq!(r.run("b.onClick = ask; heard").unwrap(), JsValue::Number(heard), "the listener after the handler runs");
    }
    assert_eq!(*asked.borrow(), ["bound"], "the second handler is ask itself, called without a text");
}

/// A handler set to `notify` calls itself with no frame between the calls, which the re-entry limit
/// ends.
#[test]
fn a_handler_that_is_notify_itself_ends_at_the_reentry_limit() {
    let (mut r, _, _) = realm(Vec::new());
    r.start("var b = new Window('dialog').add('button', undefined, 'Go'); b.onClick = b.notify; b.notify();").unwrap();
    let e = go(&mut r).expect("the run ends").unwrap_err();
    assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Reentry));
}

/// Each handler that `notify` starts from another holds the listeners its event has left, whose bytes
/// count in the heap until the event ends.
#[test]
fn the_listeners_waiting_behind_handlers_count_in_the_heap() {
    const DEEP: usize = 15;
    const LEFT: usize = 199;
    let (mut r, _, _) = realm(Vec::new());
    with_ask(&mut r);
    r.start(&format!(
        "var b = new Window('dialog').add('button', undefined, 'Go'); var depth = 0; \
         b.addEventListener('click', function () {{ if (++depth < {DEEP}) b.notify(); else ask('deep'); }}); \
         for (var k = 0; k < {LEFT}; k++) b.addEventListener('click', (function (n) {{ return function () {{ return n; }}; }})(k)); b.notify();"
    ))
    .unwrap();
    assert!(go(&mut r).is_none(), "the innermost listener waits");
    let waiting = r.collect_garbage();
    r.end();
    let ended = r.collect_garbage();
    let lists = DEEP * LEFT * size_of::<(crate::value::Value, f64)>();
    assert!(waiting - ended >= lists, "{waiting} bytes while they wait, {ended} after: less than {lists}");
}

/// A palette whose button asks, then throws, with a second click that `update()` can take.
#[test]
fn a_throw_after_a_wait_leaves_the_palette_taking_events() {
    let (mut r, calls) = palette_realm_with(vec![palette_event(1.0, click(1))], vec![palette_event(1.0, click(2))], Vec::new());
    with_ask(&mut r);
    r.run(
        "var p = new Window('palette'); var a = p.add('button', undefined, 'A'); var b = p.add('button', undefined, 'B'); var log = []; \
         a.addEventListener('click', function (e) { log.push('heard'); }); \
         a.onClick = function () { p.update(); ask('go?'); throw new Error('late'); }; b.onClick = function () { log.push('b'); }; p.show();",
    )
    .unwrap();
    take(&mut r);
    assert!(go(&mut r).is_none());
    assert_eq!(count(&calls, "paletteTake"), 0, "an update() in the handler leaves the next event waiting");
    r.answer(Data::Null).unwrap();
    let e = go(&mut r).expect("the run ends").unwrap_err();
    assert!(e.message.contains("late"), "{e:?}");
    assert_eq!(r.run("p.update(); log.join()").unwrap(), JsValue::String("b".into()), "a later update() takes the waiting event");
    assert_eq!(count(&calls, "paletteTake"), 1);
}

#[test]
fn a_throw_after_a_wait_ends_show_where_the_script_can_catch_it() {
    let (mut r, seen, _) = realm(Vec::new());
    with_ask(&mut r);
    r.start(&format!(
        "{FORM} check.onClick = function () {{ ask('go?'); throw new Error('late'); }}; var m; try {{ w.show(); }} catch (e) {{ m = e.message; }} m + w.show()"
    ))
    .unwrap();
    assert!(go(&mut r).is_none());
    r.answer(click(5)).unwrap();
    assert!(go(&mut r).is_none());
    r.answer(Data::Null).unwrap();
    assert!(go(&mut r).is_none(), "the dialog shows again");
    assert_eq!(seen.borrow().ends, vec![(0.0, false)], "the first show ended without its result");
    r.answer(click(12)).unwrap();
    assert_eq!(go(&mut r).expect("show ends").unwrap(), JsValue::String("late1".into()));
}

/// An answer that cannot be read is thrown at the handler's own call, not at `show()`.
#[test]
fn an_answer_a_handler_cannot_read_is_thrown_in_the_handler() {
    let (mut r, seen, _) = realm(Vec::new());
    with_ask(&mut r);
    r.set_data_limits(DataLimits { depth: 8, bytes: 16 << 20, entries: 1_000 });
    r.start(
        "var w = new Window('dialog'), m; var b = w.add('button', undefined, 'Ask'); \
         b.onClick = function () { try { ask('go?'); } catch (e) { m = e.name; } }; w.show() + m",
    )
    .unwrap();
    assert!(go(&mut r).is_none());
    r.answer(click(1)).unwrap();
    assert!(go(&mut r).is_none());
    let mut nested = Data::Null;
    for _ in 0..20 {
        nested = Data::Array(vec![nested]);
    }
    r.answer(nested).unwrap();
    assert!(go(&mut r).is_none(), "the dialog waits again");
    assert_eq!(seen.borrow().ends, [], "show goes on");
    r.answer(close()).unwrap();
    assert_eq!(go(&mut r).expect("show ends").unwrap(), JsValue::String("0RangeError".into()));
}

#[test]
fn a_run_ended_in_a_waiting_handler_leaves_the_palette_taking_events_and_closing() {
    let (mut r, calls) = palette_realm_with(vec![palette_event(1.0, click(1))], vec![palette_event(1.0, click(2))], Vec::new());
    with_ask(&mut r);
    r.run(
        "var p = new Window('palette'); var a = p.add('button', undefined, 'A'); var b = p.add('button', undefined, 'B'); var clicks = 0; \
         a.onClick = function () { ask('go?'); clicks = 100; }; b.onClick = function () { clicks++; }; \
         p.onClose = function () { ask('close?'); }; p.show();",
    )
    .unwrap();
    take(&mut r);
    assert!(go(&mut r).is_none());
    r.end();
    assert_eq!(r.run("p.update(); clicks").unwrap(), JsValue::Number(1.0), "a later update() takes the waiting event");
    r.start("p.close();").unwrap();
    assert!(go(&mut r).is_none());
    r.end();
    r.run("p.onClose = undefined; p.close();").unwrap();
    assert_eq!(count(&calls, "paletteClose"), 1, "a close that ended in onClose does not keep a later one from closing");
}

#[test]
fn a_limit_in_a_dialog_s_handler_ends_show_without_its_result() {
    let (mut r, seen, _) = realm(Vec::new());
    r.set_limits(Limits { fuel: 200_000, ..Limits::default() });
    r.start(&format!("{FORM} check.onClick = function () {{ for (;;) {{}} }}; w.show()")).unwrap();
    assert!(go(&mut r).is_none());
    r.answer(click(5)).unwrap();
    let e = go(&mut r).expect("the run ends").unwrap_err();
    assert!(matches!(e.kind, RunErrorKind::Limit(_)), "{e:?}");
    assert_eq!(seen.borrow().ends, vec![(0.0, false)]);
}

#[test]
fn a_handler_that_update_runs_cannot_wait() {
    let (mut r, _) = palette_realm_with(Vec::new(), vec![palette_event(1.0, click(1))], Vec::new());
    let asked = with_ask(&mut r);
    r.start(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var log = []; \
         b.onClick = function () { try { ask('go?'); } catch (e) { log.push(e.message); } }; p.show(); p.update(); log.join()",
    )
    .unwrap();
    assert_eq!(go(&mut r).expect("nothing waits").unwrap(), JsValue::String("cannot wait here".into()));
    assert!(asked.borrow().is_empty());
}

#[test]
fn a_palette_a_handler_closes_after_a_wait_runs_no_more_listeners() {
    let (mut r, calls) = palette_realm(vec![palette_event(1.0, click(1))]);
    with_ask(&mut r);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var heard = 0; \
         b.onClick = function () { ask('go?'); p.close(); }; b.addEventListener('click', function () { heard++; }); p.show();",
    )
    .unwrap();
    take(&mut r);
    assert!(go(&mut r).is_none());
    r.answer(Data::Null).unwrap();
    assert_eq!(go(&mut r).expect("the event ends").unwrap(), JsValue::Undefined);
    assert_eq!(r.run("heard").unwrap(), JsValue::Number(0.0));
    assert_eq!(count(&calls, "paletteClose"), 1);
}
