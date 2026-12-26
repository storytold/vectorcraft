//! ScriptUI's `Window`: building a dialog, its description, the events a host gives `show()`, the
//! handlers they run, and the limits on what a dialog may hold.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::*;

mod handlers;

/// What the host was given: each description, and each `end`'s result and whether it was normal.
#[derive(Default)]
struct Seen {
    descriptions: Vec<Data>,
    ends: Vec<(f64, bool)>,
}

/// The events `wait` has left to give.
type Queue = Rc<RefCell<VecDeque<Data>>>;

/// A realm whose `wait` gives the events in `events`, in order, and throws when none is left
/// (or waits, where the run can).
fn realm(events: Vec<Data>) -> (Realm, Rc<RefCell<Seen>>, Queue) {
    let mut r = Realm::new();
    r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
    let seen: Rc<RefCell<Seen>> = Rc::default();
    let queue = Rc::new(RefCell::new(VecDeque::from(events)));
    let can_wait = r.wait_flag();
    let s = seen.clone();
    let open: HostFunction = Rc::new(move |args| {
        s.borrow_mut().descriptions.push(args.into_iter().next().unwrap_or(Data::Undefined));
        Ok(Data::Undefined)
    });
    let s = seen.clone();
    let q = queue.clone();
    let wait: HostFunction = Rc::new(move |args| {
        s.borrow_mut().descriptions.push(args.into_iter().next().unwrap_or(Data::Undefined));
        match q.borrow_mut().pop_front() {
            Some(e) => Ok(e),
            None if can_wait.get() => Err(HostError::Wait),
            None => Err(HostError::Error("no event left".into())),
        }
    });
    let s = seen.clone();
    let end: HostFunction = Rc::new(move |args| {
        let n = match args.first() {
            Some(Data::Number(n)) => *n,
            _ => f64::NAN,
        };
        s.borrow_mut().ends.push((n, matches!(args.get(1), Some(Data::Bool(true)))));
        Ok(Data::Undefined)
    });
    let items = vec![("open".into(), HostItem::Function(open)), ("wait".into(), HostItem::Function(wait)), ("end".into(), HostItem::Function(end))];
    r.define_script_ui(items).unwrap();
    (r, seen, queue)
}

fn click(id: usize) -> Data {
    Data::Object(vec![("event".into(), Data::String("click".into())), ("id".into(), Data::Number(id as f64))])
}

fn change(id: usize, value: Data) -> Data {
    Data::Object(vec![("event".into(), Data::String("change".into())), ("id".into(), Data::Number(id as f64)), ("value".into(), value)])
}

fn close() -> Data {
    Data::Object(vec![("event".into(), Data::String("close".into()))])
}

fn field<'a>(d: &'a Data, name: &str) -> &'a Data {
    match d {
        Data::Object(fields) => fields.iter().find(|(k, _)| k == name).map_or(&Data::Undefined, |(_, v)| v),
        _ => &Data::Undefined,
    }
}

fn nodes(d: &Data) -> Vec<Data> {
    match field(d, "nodes") {
        Data::Array(a) => a.clone(),
        _ => Vec::new(),
    }
}

/// Every built control, in the order the description lists them: 0 is the dialog.
const FORM: &str = r#"
    var w = new Window("dialog", "Form");
    var g = w.add("group");
    var label = g.add("statictext", undefined, "Name:");
    var name = g.add("edittext", undefined, "first");
    var p = w.add("panel", undefined, "Options");
    var check = p.add("checkbox", undefined, "Bold");
    var r1 = p.add("radiobutton", undefined, "A");
    var r2 = p.add("radiobutton", undefined, "B");
    var drop = p.add("dropdownlist", undefined, ["x", "y", "z"]);
    var box = p.add("listbox", undefined, ["one", "two"]);
    var slide = p.add("slider", undefined, 5, 0, 10);
    var bar = p.add("progressbar", undefined, 3, 10);
    var ok = w.add("button", undefined, "OK");
    var cancel = w.add("button", undefined, "Cancel", {name: "cancel"});
"#;

#[test]
fn a_dialog_with_each_control_gives_back_the_values_the_person_set() {
    let events = vec![
        change(3, Data::String("second".into())),
        click(5),
        click(6),
        click(7),
        change(8, Data::Number(2.0)),
        change(9, Data::Number(1.0)),
        change(10, Data::Number(7.5)),
        click(12),
    ];
    let (mut r, seen, _) = realm(events);
    let source = format!(
        "{FORM} var result = w.show(); [result, name.text, check.value, r1.value, r2.value, drop.selection.text, box.selection.index, slide.value, bar.value].join('|')"
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("1|second|true|false|true|z|1|7.5|3".into()));
    let seen = seen.borrow();
    let first = nodes(&seen.descriptions[0]);
    let kinds: Vec<String> = first
        .iter()
        .map(|n| match field(n, "kind") {
            Data::String(s) => s.clone(),
            _ => String::new(),
        })
        .collect();
    let want = [
        "dialog",
        "group",
        "statictext",
        "edittext",
        "panel",
        "checkbox",
        "radiobutton",
        "radiobutton",
        "dropdownlist",
        "listbox",
        "slider",
        "progressbar",
        "button",
        "button",
    ];
    assert_eq!(kinds, want);
    assert_eq!(field(&first[3], "parent"), &Data::Number(1.0), "the field is in the group");
    assert_eq!(field(&first[8], "items"), &Data::Array(vec![Data::String("x".into()), Data::String("y".into()), Data::String("z".into())]));
    assert_eq!(field(&first[10], "maxvalue"), &Data::Number(10.0));
    assert_eq!(field(&seen.descriptions[0], "defaultElement"), &Data::Number(12.0), "OK is the default element by its text");
    assert_eq!(field(&seen.descriptions[0], "cancelElement"), &Data::Number(13.0), "Cancel is the cancel element by its name");
    assert_eq!(seen.ends, vec![(1.0, true)]);
}

#[test]
fn the_default_and_cancel_buttons_close_with_1_and_2_and_a_close_gives_0() {
    for (event, want) in [(click(12), 1.0), (click(13), 2.0), (close(), 0.0)] {
        let (mut r, _, _) = realm(vec![event]);
        assert_eq!(r.run(&format!("{FORM} w.show()")).unwrap(), JsValue::Number(want));
    }
}

#[test]
fn a_button_with_a_handler_does_not_close_the_dialog() {
    let (mut r, _, _) = realm(vec![click(12), click(13)]);
    let source = format!("{FORM} var clicks = 0; ok.onClick = function () {{ clicks++; }}; [w.show(), clicks].join()");
    assert_eq!(r.run(&source).unwrap(), JsValue::String("2,1".into()));
}

#[test]
fn close_gives_its_result_and_on_close_can_keep_the_dialog_open() {
    let (mut r, seen, _) = realm(vec![click(5), click(5)]);
    let source = format!(
        "{FORM} var asked = 0; check.onClick = function () {{ w.close(7); }}; w.onClose = function () {{ asked++; return asked > 1; }}; [w.show(), asked].join()"
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("7,2".into()));
    assert_eq!(seen.borrow().ends, vec![(7.0, true)]);
}

#[test]
fn close_in_on_show_ends_show_without_waiting() {
    let (mut r, seen, _) = realm(Vec::new());
    assert_eq!(r.run(&format!("{FORM} w.onShow = function () {{ w.close(4); }}; w.show()")).unwrap(), JsValue::Number(4.0));
    assert_eq!(seen.borrow().descriptions.len(), 1, "only open saw the dialog");
}

#[test]
fn handlers_change_other_controls_and_the_next_description_shows_it() {
    let (mut r, seen, _) = realm(vec![click(5), click(12)]);
    let source =
        format!("{FORM} check.onClick = function () {{ name.text = check.value ? 'on' : 'off'; slide.enabled = false; }}; w.show(); name.text");
    assert_eq!(r.run(&source).unwrap(), JsValue::String("on".into()));
    let seen = seen.borrow();
    let after = nodes(&seen.descriptions[2]);
    assert_eq!(field(&after[3], "text"), &Data::String("on".into()));
    assert_eq!(field(&after[10], "enabled"), &Data::Bool(false));
}

#[test]
fn on_change_runs_after_on_changing() {
    let (mut r, _, _) = realm(vec![change(3, Data::String("x".into())), click(12)]);
    let source = format!(
        "{FORM} var log = []; name.onChanging = function () {{ log.push('changing ' + name.text); }}; name.onChange = function () {{ log.push('change'); }}; w.show(); log.join()"
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("changing x,change".into()));
}

#[test]
fn a_handler_that_loops_ends_the_run_at_its_fuel() {
    let (mut r, seen, _) = realm(vec![click(5)]);
    r.set_limits(Limits { fuel: 200_000, ..Limits::default() });
    let e = r.run(&format!("{FORM} check.onClick = function () {{ for (;;) {{}} }}; w.show()")).unwrap_err();
    assert!(matches!(e.kind, RunErrorKind::Limit(_)), "{e:?}");
    assert_eq!(seen.borrow().ends, vec![(0.0, false)], "show ended without its result");
}

#[test]
fn a_dialog_cannot_be_shown_inside_its_own_or_another_show() {
    let (mut r, _, _) = realm(vec![click(5), click(12)]);
    let source = format!(
        "{FORM} var errors = []; check.onClick = function () {{ try {{ w.show(); }} catch (e) {{ errors.push(e.message); }} try {{ new Window('dialog').show(); }} catch (e) {{ errors.push(e.message); }} }}; w.show(); errors.join('|')"
    );
    assert_eq!(
        r.run(&source).unwrap(),
        JsValue::String("show: this dialog is already showing|show: a dialog cannot open while another dialog is showing".into())
    );
}

#[test]
fn a_dialog_can_be_shown_again_after_it_closed() {
    let (mut r, _, _) = realm(vec![click(12), click(13)]);
    assert_eq!(r.run(&format!("{FORM} [w.show(), w.show()].join()")).unwrap(), JsValue::String("1,2".into()));
}

/// An event the host gives a waiting `show()` that cannot be read is thrown at `show()`, and the
/// dialog is no longer showing, so it can be shown again.
#[test]
fn an_event_that_cannot_be_read_ends_show_and_the_dialog_can_show_again() {
    let (mut r, seen, _) = realm(Vec::new());
    r.set_data_limits(DataLimits { depth: 8, bytes: 16 << 20, entries: 1_000 });
    let mut nested = Data::Null;
    for _ in 0..20 {
        nested = Data::Array(vec![nested]);
    }
    r.start("var w = new Window('dialog'), m = 'none'; try { w.show(); } catch (e) { m = e.name; } m + '|' + w.show()").unwrap();
    assert_eq!(r.advance(100_000).unwrap(), Progress::Paused);
    assert!(r.waits());
    r.answer(nested).unwrap();
    assert_eq!(seen.borrow().ends, vec![(0.0, false)], "show ended without its result");
    assert_eq!(r.advance(100_000).unwrap(), Progress::Paused);
    assert!(r.waits(), "the second show waits for its event");
    r.answer(close()).unwrap();
    let mut out = r.advance(100_000).unwrap();
    while out == Progress::Paused {
        out = r.advance(100_000).unwrap();
    }
    assert_eq!(out, Progress::Done(JsValue::String("RangeError|0".into())));
    assert_eq!(seen.borrow().ends, vec![(0.0, false), (0.0, true)]);
}

/// A realm whose `end` stops the run (an Abort) when `show()` ends without its result, whose
/// `open` throws when `open_fails`, and whose `wait` gives `events` in order, then waits.
fn stopping_realm(open_fails: bool, events: Vec<Data>) -> Realm {
    let mut r = Realm::new();
    r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
    let queue = RefCell::new(VecDeque::from(events));
    let open: HostFunction = Rc::new(move |_| if open_fails { Err(HostError::Error("no window".into())) } else { Ok(Data::Undefined) });
    let wait: HostFunction = Rc::new(move |_| queue.borrow_mut().pop_front().ok_or(HostError::Wait));
    let end: HostFunction = Rc::new(|args| match args.get(1) {
        Some(Data::Bool(true)) => Ok(Data::Undefined),
        _ => Err(HostError::Abort("stopped by the host".into())),
    });
    let items = vec![("open".into(), HostItem::Function(open)), ("wait".into(), HostItem::Function(wait)), ("end".into(), HostItem::Function(end))];
    r.define_script_ui(items).unwrap();
    r
}

fn is_host_stop(e: &RunError) -> bool {
    e.kind == RunErrorKind::Limit(LimitKind::Host) && e.message == "stopped by the host"
}

/// A stop the host's `end` gives when `show()` fails ends the run: the script cannot catch the
/// failure and go on, whether the event could not be read, the host call threw or a handler threw.
#[test]
fn a_stop_from_end_when_show_fails_ends_the_run() {
    let caught = "var w = new Window('dialog'); var b = w.add('button', undefined, 'Go'); \
                  b.onClick = function () { throw new Error('handler'); }; \
                  try { w.show(); } catch (e) {} 'went on'";

    let mut r = stopping_realm(false, Vec::new());
    r.set_data_limits(DataLimits { depth: 8, bytes: 16 << 20, entries: 1_000 });
    let mut nested = Data::Null;
    for _ in 0..20 {
        nested = Data::Array(vec![nested]);
    }
    r.start(caught).unwrap();
    assert_eq!(r.advance(100_000).unwrap(), Progress::Paused);
    assert!(r.waits());
    let answered = r.answer(nested);
    assert!(answered.as_ref().is_err_and(is_host_stop), "unreadable event: {answered:?}");

    let mut r = stopping_realm(true, Vec::new());
    let ran = r.run(caught);
    assert!(ran.as_ref().is_err_and(is_host_stop), "open threw: {ran:?}");

    let mut r = stopping_realm(false, vec![click(1)]);
    let ran = r.run(caught);
    assert!(ran.as_ref().is_err_and(is_host_stop), "handler threw: {ran:?}");
}

#[test]
fn types_that_are_not_available_yet_throw_errors_that_say_so() {
    for (source, want) in [
        ("new Window('window')", "Window: a window of type window is not available yet; use dialog or palette"),
        ("new Window('window { b: Button {} }')", "Window: a window of type window is not available yet; use dialog or palette"),
        ("new Window('palette')", "Window: this host shows no palettes"),
        ("new Window('palette { b: Button {} }')", "Window: this host shows no palettes"),
        ("new Window('dialog').add('p: TabbedPanel {}')", "add: the control type tabbedpanel is not available yet"),
        ("new Window('dialog').add('tabbedpanel')", "add: the control type tabbedpanel is not available yet"),
        ("new Window('dialog').add('wobble')", "add: there is no control type wobble"),
        ("new Window('dialog').add('button').add('button')", "add: a button holds no controls"),
        (
            "new Window('dialog').add('listbox', undefined, [], {multiselect: true})",
            "add: a list box that selects several items is not available yet",
        ),
    ] {
        let (mut r, _, _) = realm(Vec::new());
        let e = r.run(&format!("try {{ {source}; 'made' }} catch (e) {{ e.message }}")).unwrap();
        assert_eq!(e, JsValue::String(want.into()), "{source}");
    }
}

/// A dialog built from a resource specification: 0 is the dialog, 1 the panel, 2 its group, 3 the
/// static text, 4 the edit field, 5 the button group, 6 OK and 7 Cancel.
const RESOURCE_FORM: &str = r#"
    var w = new Window("dialog { text: 'Form', ignored: 1, \
        msg: Panel { orientation: 'column', alignChildren: ['right', 'top'], text: 'Messages', \
            title: Group { st: StaticText { text: 'Title:' }, et: EditText { text: 'Sample', characters: 35 } } \
        } \
        buttons: Group { \
            ok: Button { text: 'Build', properties: {name: 'ok'} }, \
            no: Button { text: 'Cancel', properties: {name: 'cancel'} } \
        } \
    }", "not read", [0, 0, 10, 10]);
"#;

#[test]
fn a_resource_specification_builds_the_controls_it_names() {
    let (mut r, seen, _) = realm(vec![change(4, Data::String("typed".into())), click(6)]);
    let rest = r#"
        var t = w.msg.title;
        var shape = [w.text, w.bounds === undefined, w.children.length, w.msg.type, w.msg.text, w.msg.orientation, w.msg.alignChildren.join(),
            t.parent === w.msg, t.st.type, t.st.text, t.et.type, t.et.characters, w.buttons.ok.name, w.buttons.no.name, w.ignored].join('|');
        var p = w.add("more: Panel { text: 'More', e: EditText { properties: {multiline: true}, text: 'x' }, l: DropDownList { properties: {items: ['a', 'b']} } }");
        var added = [p.parent === w, w.more === undefined, p.e.properties.multiline, p.l.items.length, p.l.items[1].text].join('|');
        p.parent.remove(p);
        [shape, added, w.show(), t.et.text].join('#')
    "#;
    let source = format!("{RESOURCE_FORM} {rest}");
    assert_eq!(
        r.run(&source).unwrap(),
        JsValue::String(
            "Form|true|2|panel|Messages|column|right,top|true|statictext|Title:|edittext|35|ok|cancel|1#true|true|true|2|b#1#typed".into()
        )
    );
    let seen = seen.borrow();
    assert_eq!(nodes(&seen.descriptions[0]).len(), 8, "the dialog lists the controls the specification names");
}

#[test]
fn a_resource_slider_and_progress_bar_take_their_creation_properties_and_values() {
    let (mut r, _, _) = realm(Vec::new());
    let source = "var w = new Window(\"dialog { \
        s: Slider { properties: {name: 'size'}, minvalue: 2, maxvalue: 20, value: 7 }, \
        p: ProgressBar { properties: {name: 'done', alignment: 'fill'}, maxvalue: 50, value: 5 } }\"); \
        [w.s.name, w.s.minvalue, w.s.maxvalue, w.s.value, w.findElement('size') === w.s, w.p.name, w.p.alignment, w.p.maxvalue, w.p.value].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("size|2|20|7|true|done|fill|50|5".into()));
}

#[test]
fn a_resource_list_s_items_are_the_items_the_dialog_shows() {
    let (mut r, _, _) = realm(vec![change(1, Data::Number(2.0)), click(2)]);
    let source = "var w = new Window(\"dialog { l: DropDownList { items: ['a', 'b', 'c'], selection: 1 }, ok: Button { text: 'OK' } }\"); \
        var before = [w.l.items.length, w.l.selection.text].join(); [before, w.show(), w.l.selection.text].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("3,b|1|c".into()));
    let (mut r, _, _) = realm(Vec::new());
    let both =
        r.run("try { new Window(\"dialog { l: ListBox { items: ['a'], properties: {items: ['b']} } }\"); 'made' } catch (e) { e.name }").unwrap();
    assert_eq!(both, JsValue::String("TypeError".into()), "items given both ways");
    let object = r
        .run("try { new Window(\"dialog { l: ListBox { items: {}, properties: {name: 'choices'} } }\"); 'made' } catch (e) { e.name + ': ' + e.message }")
        .unwrap();
    assert_eq!(object, JsValue::String("TypeError: items: give a list's items as an array".into()), "an object is not item texts");
    let none = r
        .run("var n = new Window(\"dialog { l: ListBox { items: null, properties: {name: 'choices'} } }\"); [n.l.items.length, n.l.name].join()")
        .unwrap();
    assert_eq!(none, JsValue::String("0,choices".into()));
}

#[test]
fn an_edit_field_s_and_a_static_text_s_characters_reach_the_description() {
    let (mut r, seen, _) = realm(vec![close()]);
    r.run("var w = new Window(\"dialog { e: EditText { text: 'Sample', characters: 35 }, s: StaticText { text: 'Hi' } }\"); w.show()").unwrap();
    let first = nodes(&seen.borrow().descriptions[0]);
    assert_eq!(field(&first[1], "characters"), &Data::Number(35.0));
    assert_eq!(field(&first[2], "characters"), &Data::Undefined, "a control without characters gives none");
}

#[test]
fn a_malformed_resource_specification_throws_a_syntax_error() {
    for source in [
        "new Window('dialog { b: Button { text: } }')",
        "new Window('dialog { b: Button {} ')",
        "new Window('dialog {} trailing')",
        "new Window('dialog').add('g: Group { v: orange }')",
        "new Window('dialog').add('g: Group { o: { b: Button {} } }')",
        "new Window('dialog').add('g: Group')",
        "new Window('main: Dialog')",
    ] {
        let (mut r, _, _) = realm(Vec::new());
        let e = r.run(&format!("try {{ {source}; 'made' }} catch (e) {{ e.name }}")).unwrap();
        assert_eq!(e, JsValue::String("SyntaxError".into()), "{source}");
    }
    let (mut r, _, _) = realm(Vec::new());
    let unknown = r.run("try { new Window('dialog { b: Wobble {} }'); 'made' } catch (e) { e.message }").unwrap();
    assert_eq!(unknown, JsValue::String("add: there is no control type wobble".into()));
}

#[test]
fn a_resource_specification_keeps_to_the_dialog_limits() {
    let (mut r, _, _) = realm(Vec::new());
    let many = r
        .run(&format!(
            "var s = 'dialog {{'; for (var i = 0; i <= {}; i++) s += ' b' + i + ': Button {{}}'; s += ' }}'; \
             try {{ new Window(s); 'made' }} catch (e) {{ e.name }}",
            scriptui::MAX_CONTROLS
        ))
        .unwrap();
    assert_eq!(many, JsValue::String("RangeError".into()));
    let fits = r
        .run(&format!(
            "var s = 'dialog {{'; for (var i = 0; i < {}; i++) s += ' b' + i + ': Button {{}}'; s += ' }}'; new Window(s).children.length",
            scriptui::MAX_CONTROLS
        ))
        .unwrap();
    assert_eq!(fits, JsValue::Number(scriptui::MAX_CONTROLS as f64));
    let added = r
        .run(&format!(
            "var w = new Window('dialog'); for (var i = 0; i < {}; i++) w.add('button'); \
             var e = ''; try {{ w.add('g: Group {{ a: Button {{}}, b: Button {{}} }}'); }} catch (x) {{ e = x.name; }} [e, w.children.length].join()",
            scriptui::MAX_CONTROLS - 2
        ))
        .unwrap();
    assert_eq!(added, JsValue::String(format!("RangeError,{}", scriptui::MAX_CONTROLS - 1)), "the group took a place before its second button");
    let kept =
        r.run("var g = w.children[w.children.length - 1]; [g.type, g.children.length, g.a === g.children[0], g.b === undefined].join()").unwrap();
    assert_eq!(kept, JsValue::String("group,1,true,true".into()), "the first button stays in the group");
    let nested = |depth: usize| {
        format!(
            "var s = ''; for (var d = 0; d < {depth}; d++) s += 'g: Group {{ '; for (d = 0; d < {depth}; d++) s += '}} '; \
             try {{ var c = new Window('dialog {{ ' + s + '}}'); while (c.g) c = c.g; 'made ' + c.type }} catch (e) {{ e.name }}"
        )
    };
    assert_eq!(r.run(&nested(scriptui::MAX_DEPTH)).unwrap(), JsValue::String("made group".into()));
    assert_eq!(r.run(&nested(scriptui::MAX_DEPTH + 1)).unwrap(), JsValue::String("RangeError".into()));
}

#[test]
fn too_many_controls_too_deep_a_nesting_and_too_long_a_text_are_refused() {
    let (mut r, _, _) = realm(Vec::new());
    let many =
        r.run("var w = new Window('dialog'); try { for (var i = 0; i < 100000; i++) w.add('button'); } catch (e) { [e.name, i].join() }").unwrap();
    assert_eq!(many, JsValue::String(format!("RangeError,{}", scriptui::MAX_CONTROLS)));
    let deep =
        r.run("var c = new Window('dialog'); try { for (var d = 0; d < 1000; d++) c = c.add('group'); } catch (e) { [e.name, d].join() }").unwrap();
    assert_eq!(deep, JsValue::String(format!("RangeError,{}", scriptui::MAX_DEPTH)));
    let items = r.run("var l = new Window('dialog').add('dropdownlist'); try { for (var n = 0; n < 5000; n++) l.add('item', n); } catch (e) { [e.name, n].join() }").unwrap();
    assert_eq!(items, JsValue::String(format!("RangeError,{}", scriptui::MAX_ITEMS)));
    let long = r
        .run("var w = new Window('dialog'); w.add('statictext', undefined, new Array(20000).join('x')); try { w.show(); } catch (e) { e.message }")
        .unwrap();
    assert_eq!(long, JsValue::String("show: a control's text is longer than 16 KiB".into()));
}

#[test]
fn an_add_that_a_getter_or_a_conversion_reenters_keeps_to_the_limits() {
    let (mut r, _, _) = realm(Vec::new());
    let controls = r
        .run(
            "var w = new Window('dialog'); for (var i = 0; i < 511; i++) w.add('button'); \
             var props = {}; Object.defineProperty(props, 'name', {get: function () { w.add('button'); return 'n'; }}); \
             var e = ''; try { w.add('button', undefined, 'x', props); } catch (x) { e = x.name; } [e, w.children.length].join()",
        )
        .unwrap();
    assert_eq!(controls, JsValue::String(format!("RangeError,{}", scriptui::MAX_CONTROLS)), "the getter took the last place");
    let items = r
        .run(
            "var w = new Window('dialog'); var l = w.add('listbox'); for (var n = 0; n < 1023; n++) l.add('item', 'i'); \
             var t = {toString: function () { l.add('item', 'inner'); return 'outer'; }}; \
             var e = ''; try { l.add('item', t); } catch (x) { e = x.name; } [e, l.items.length].join()",
        )
        .unwrap();
    assert_eq!(items, JsValue::String(format!("RangeError,{}", scriptui::MAX_ITEMS)), "the conversion took the last place");
}

#[test]
fn a_new_list_s_items_count_only_once_it_is_added_and_too_many_are_refused_unread() {
    let (mut r, _, _) = realm(Vec::new());
    let failed = r
        .run(
            "var w = new Window('dialog'); var l = w.add('listbox'); for (var n = 0; n < 1022; n++) l.add('item', 'i'); \
             var bad = {toString: function () { throw new Error('no text'); }}; \
             var e = ''; try { w.add('dropdownlist', undefined, ['a', bad]); } catch (x) { e = x.message; } \
             l.add('item', 'y'); l.add('item', 'z'); [e, l.items.length, w.children.length].join()",
        )
        .unwrap();
    assert_eq!(failed, JsValue::String(format!("no text,{},1", scriptui::MAX_ITEMS)), "the list that was not added took no places");
    let long = r
        .run(
            "var w = new Window('dialog'); var read = false; var a = new Array(5000); a[0] = {toString: function () { read = true; return 'x'; }}; \
             var e = ''; try { w.add('listbox', undefined, a); } catch (x) { e = x.name; } [e, read, w.children.length].join()",
        )
        .unwrap();
    assert_eq!(long, JsValue::String("RangeError,false,0".into()), "an array longer than the limit is refused before its items are read");
}

#[test]
fn a_collection_while_a_bounds_or_margins_value_is_read_keeps_that_value() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = "function heavy(n) { return {valueOf: function () { var junk = []; for (var k = 0; k < 50000; k++) junk.push({}); return n; }}; } \
        var w = new Window('dialog'); var b = w.add('button', undefined, 'Go'); \
        Object.defineProperty(b, 'bounds', {get: function () { return {left: heavy(1), top: 2, right: 30, bottom: 40}; }}); \
        Object.defineProperty(w, 'margins', {get: function () { return [heavy(3), 4, 5, 6]; }}); \
        w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(0.0));
    let seen = seen.borrow();
    let first = nodes(&seen.descriptions[0]);
    let numbers = |v: &[f64]| Data::Array(v.iter().map(|n| Data::Number(*n)).collect());
    assert_eq!(field(&first[1], "bounds"), &numbers(&[1.0, 2.0, 30.0, 40.0]));
    assert_eq!(field(&first[0], "margins"), &numbers(&[3.0, 4.0, 5.0, 6.0]));
}

#[test]
fn a_list_a_later_getter_changes_is_described_as_the_person_picks_from_it() {
    let (mut r, seen, _) = realm(vec![change(1, Data::Number(0.0)), click(2)]);
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['A']); var b = w.add('button', undefined, 'OK'); \
        var swapped = false; Object.defineProperty(b, 'text', {get: function () { if (!swapped) { swapped = true; l.removeAll(); l.add('item', 'B'); } return 'OK'; }}); \
        var picked = ''; l.onChange = function () { picked = l.selection.text; }; w.show(); picked";
    assert_eq!(r.run(source).unwrap(), JsValue::String("B".into()));
    let seen = seen.borrow();
    assert_eq!(
        field(&nodes(&seen.descriptions[0])[1], "items"),
        &Data::Array(vec![Data::String("B".into())]),
        "the description shows the list as it is"
    );
    let (mut r, _, _) = realm(Vec::new());
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['A']); var b = w.add('button', undefined, 'OK'); \
        Object.defineProperty(b, 'text', {get: function () { l.removeAll(); l.add('item', 'B'); return 'OK'; }}); \
        try { w.show(); } catch (e) { e.message }";
    assert_eq!(r.run(source).unwrap(), JsValue::String("show: a list's items or a container's controls changed while the dialog was read".into()));
}

#[test]
fn a_list_item_text_a_later_getter_changes_is_described_as_the_person_picks_from_it() {
    let (mut r, seen, _) = realm(vec![change(1, Data::Number(0.0)), click(2)]);
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['A']); var b = w.add('button', undefined, 'OK'); \
        var swapped = false; Object.defineProperty(b, 'text', {get: function () { if (!swapped) { swapped = true; l.items[0].text = 'B'; } return 'OK'; }}); \
        var picked = ''; l.onChange = function () { picked = l.selection.text; }; w.show(); picked";
    assert_eq!(r.run(source).unwrap(), JsValue::String("B".into()));
    let seen = seen.borrow();
    assert_eq!(
        field(&nodes(&seen.descriptions[0])[1], "items"),
        &Data::Array(vec![Data::String("B".into())]),
        "the description shows the text the item has"
    );
    let (mut r, _, _) = realm(Vec::new());
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['A']); var b = w.add('button', undefined, 'OK'); var n = 0; \
        Object.defineProperty(b, 'text', {get: function () { l.items[0].text = 'T' + n++; return 'OK'; }}); \
        try { w.show(); } catch (e) { e.message }";
    assert_eq!(r.run(source).unwrap(), JsValue::String("show: a list's items or a container's controls changed while the dialog was read".into()));
}

#[test]
fn a_control_a_later_getter_removes_is_not_in_the_description() {
    let (mut r, seen, _) = realm(vec![click(1)]);
    let source = "var w = new Window('dialog'); var ok = w.add('button', undefined, 'OK'); var b = w.add('button', undefined, 'Go'); \
        var gone = false; Object.defineProperty(b, 'text', {get: function () { if (!gone) { gone = true; w.remove(ok); } return 'Go'; }}); \
        var went = 0; b.onClick = function () { went++; w.close(5); }; ok.onClick = function () { went = -1; }; [w.show(), went].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("5,1".into()), "the click at index 1 reaches Go, which the dialog still holds");
    let seen = seen.borrow();
    let first = nodes(&seen.descriptions[0]);
    assert_eq!(first.len(), 2, "the removed OK button is not described");
    assert_eq!(field(&first[1], "text"), &Data::String("Go".into()));
    let (mut r, _, _) = realm(Vec::new());
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'Go'); \
        Object.defineProperty(b, 'text', {get: function () { w.add('statictext', undefined, 'more'); return 'Go'; }}); \
        try { w.show(); } catch (e) { e.message }";
    assert_eq!(r.run(source).unwrap(), JsValue::String("show: a list's items or a container's controls changed while the dialog was read".into()));
}

#[test]
fn a_list_s_initial_items_are_read_through_their_getters() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = "var a = ['x']; Object.defineProperty(a, 0, {get: function () { return 'A'; }}); \
        var w = new Window('dialog'); w.add('listbox', undefined, a); w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(0.0));
    let seen = seen.borrow();
    assert_eq!(field(&nodes(&seen.descriptions[0])[1], "items"), &Data::Array(vec![Data::String("A".into())]));
}

#[test]
fn an_object_made_to_look_like_a_container_charges_nothing_to_the_dialog() {
    let (mut r, _, _) = realm(Vec::new());
    let source = format!(
        "var w = new Window('dialog'); var fake = {{__vcKind: 'group', __vcWindow: w, __vcDepth: 0, __vcKids: []}}; \
         fake.add = w.add; var e = ''; try {{ fake.add('button'); }} catch (x) {{ e = x.name; }} \
         var l = w.add('listbox'); var fl = {{__vcKind: 'listbox', __vcWindow: w, __vcItems: []}}; fl.add = l.add; \
         var f = ''; try {{ fl.add('item', 'A'); }} catch (x) {{ f = x.name; }} \
         for (var n = 1; n < {}; n++) w.add('statictext'); [e, f, w.children.length].join()",
        scriptui::MAX_CONTROLS
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String(format!("TypeError,TypeError,{}", scriptui::MAX_CONTROLS)));
}

#[test]
fn find_element_skips_a_control_a_name_getter_removes() {
    let (mut r, _, _) = realm(Vec::new());
    let source = "function heavy() { var junk = []; for (var k = 0; k < 50000; k++) junk.push({}); } \
        var w = new Window('dialog'); var a = w.add('button'); var b = w.add('button', undefined, 'B', {name: 'b'}); \
        Object.defineProperty(a, 'name', {get: function () { w.remove(b); b = null; heavy(); return 'a'; }}); \
        String(w.findElement('b'))";
    assert_eq!(r.run(source).unwrap(), JsValue::String("null".into()));
}

#[test]
fn a_close_that_on_close_asks_for_is_part_of_the_close_it_refuses() {
    let (mut r, _, _) = realm(vec![close(), click(1)]);
    let source = "var w = new Window('dialog'); w.add('button', undefined, 'OK'); var asked = 0; \
        w.onClose = function () { asked++; if (asked == 1) { w.close(7); return false; } }; [w.show(), asked].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("1,2".into()), "the refused close waits for the click on OK");
}

#[test]
fn a_hidden_or_disabled_ok_button_is_not_the_default_found_by_its_text() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = "var w = new Window('dialog'); w.add('button', undefined, 'OK').enabled = false; w.add('button', undefined, 'OK').visible = false; \
        w.add('button', undefined, 'OK'); w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(0.0));
    assert_eq!(field(&seen.borrow().descriptions[0], "defaultElement"), &Data::Number(3.0), "the OK button that can be clicked is the default");
}

#[test]
fn an_ok_button_in_a_hidden_or_disabled_group_is_not_the_default_found_by_its_text() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = "var w = new Window('dialog'); var off = w.add('group'); off.enabled = false; off.add('button', undefined, 'OK'); \
        var hid = w.add('group'); hid.visible = false; hid.add('group').add('button', undefined, 'Cancel'); \
        w.add('button', undefined, 'OK'); w.add('button', undefined, 'Cancel'); w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(0.0));
    let described = &seen.borrow().descriptions[0];
    assert_eq!(field(described, "defaultElement"), &Data::Number(6.0), "the OK button outside the disabled group is the default");
    assert_eq!(field(described, "cancelElement"), &Data::Number(7.0), "the Cancel button outside the hidden group is the cancel element");
}

#[test]
fn an_ok_or_cancel_button_in_a_hidden_or_disabled_group_is_not_found_by_its_text() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = "var w = new Window('dialog'); var g = w.add('group'); g.add('button', undefined, 'OK'); g.add('button', undefined, 'Cancel'); \
        g.visible = false; var h = w.add('panel'); h.add('group').add('button', undefined, 'OK'); h.enabled = false; \
        w.add('button', undefined, 'OK'); w.add('button', undefined, 'Cancel'); w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(0.0));
    let seen = seen.borrow();
    assert_eq!(field(&seen.descriptions[0], "defaultElement"), &Data::Number(7.0), "the OK button outside the groups is the default");
    assert_eq!(field(&seen.descriptions[0], "cancelElement"), &Data::Number(8.0), "the Cancel button outside the group is the cancel button");
}

#[test]
fn an_edit_field_that_hides_its_text_is_refused_when_shown() {
    let (mut r, seen, _) = realm(Vec::new());
    let source = "var w = new Window('dialog'); w.add('edittext', undefined, 'secret', {noecho: true}); try { w.show(); } catch (e) { e.message }";
    assert_eq!(r.run(source).unwrap(), JsValue::String("show: an edit field that hides its text (noecho) is not available yet".into()));
    assert!(seen.borrow().descriptions.is_empty(), "the dialog never opens");
}

#[test]
fn a_bounds_value_that_is_not_finite_is_refused_when_shown() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r.run("var w = new Window('dialog'); w.add('button', [0, 0, Infinity, 20]); try { w.show(); } catch (e) { e.name }").unwrap();
    assert_eq!(v, JsValue::String("RangeError".into()));
}

#[test]
fn a_script_cannot_change_a_dialog_s_controls_behind_its_back() {
    let (mut r, _, _) = realm(vec![click(1)]);
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'OK'); \
        w.children.push(w); w.__vcKids = []; try { w.__vcKids.push(w); } catch (e) {} b.__vcKind = 'dialog'; w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(1.0));
}

#[test]
fn a_show_that_waits_resumes_with_the_host_s_answer() {
    let (mut r, seen, queue) = realm(Vec::new());
    r.start(&format!("{FORM} check.onClick = function () {{ name.text = 'clicked'; }}; var n = w.show(); n + ':' + name.text")).unwrap();
    assert_eq!(r.advance(1_000_000).unwrap(), Progress::Paused);
    assert!(r.waits(), "show waits at open's first wait");
    r.answer(click(5)).unwrap();
    assert_eq!(r.advance(1_000_000).unwrap(), Progress::Paused);
    assert!(r.waits(), "show waits again after the handler");
    queue.borrow_mut().push_back(click(12));
    r.answer(click(5)).unwrap();
    assert_eq!(r.advance(1_000_000).unwrap(), Progress::Done(JsValue::String("1:clicked".into())));
    assert_eq!(seen.borrow().ends, vec![(1.0, true)]);
}

/// What a palette host was asked: each call's name and its palette id (0 for none).
type Calls = Rc<RefCell<Vec<(String, f64)>>>;

/// A realm with palette host functions: `paletteShow` gives ids from 1, and `paletteEvent` gives
/// the events in `events`, in order, then `null`.
fn palette_realm(events: Vec<Data>) -> (Realm, Calls) {
    palette_realm_with(events, Vec::new(), Vec::new())
}

/// [`palette_realm`], whose `paletteTake` also gives the events in `taken`, in order, then `null`,
/// whose `palettePending` says whether any of them is left, and whose `paletteDraw` gives the
/// answers in `draws`, in order, then `false`.
fn palette_realm_with(events: Vec<Data>, taken: Vec<Data>, draws: Vec<bool>) -> (Realm, Calls) {
    let mut r = Realm::new();
    r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
    let calls: Calls = Rc::default();
    let events = Rc::new(RefCell::new(VecDeque::from(events)));
    let id_of = |args: &[Data], at: usize| match args.get(at) {
        Some(Data::Number(n)) => *n,
        _ => 0.0,
    };
    let record = |name: &'static str, at: usize| -> HostFunction {
        let c = calls.clone();
        Rc::new(move |args| {
            c.borrow_mut().push((name.to_string(), id_of(&args, at)));
            Ok(Data::Undefined)
        })
    };
    let c = calls.clone();
    let show: HostFunction = Rc::new(move |args| {
        let given = id_of(&args, 1);
        let id = if given > 0.0 { given } else { 1.0 + c.borrow().iter().filter(|(n, _)| n == "paletteShow").count() as f64 };
        c.borrow_mut().push(("paletteShow".into(), id));
        Ok(Data::Number(id))
    });
    let event: HostFunction = Rc::new(move |_| Ok(events.borrow_mut().pop_front().unwrap_or(Data::Null)));
    let taken = Rc::new(RefCell::new(VecDeque::from(taken)));
    let c = calls.clone();
    let left = taken.clone();
    let take: HostFunction = Rc::new(move |_| {
        c.borrow_mut().push(("paletteTake".into(), 0.0));
        Ok(left.borrow_mut().pop_front().unwrap_or(Data::Null))
    });
    let c = calls.clone();
    let pending: HostFunction = Rc::new(move |_| {
        c.borrow_mut().push(("palettePending".into(), 0.0));
        Ok(Data::Bool(!taken.borrow().is_empty()))
    });
    let draws = RefCell::new(VecDeque::from(draws));
    let c = calls.clone();
    let draw: HostFunction = Rc::new(move |_| {
        c.borrow_mut().push(("paletteDraw".into(), 0.0));
        Ok(Data::Bool(draws.borrow_mut().pop_front().unwrap_or(false)))
    });
    let none: HostFunction = Rc::new(|_| Err(HostError::Error("no dialog here".into())));
    let items = vec![
        ("open".into(), HostItem::Function(none.clone())),
        ("wait".into(), HostItem::Function(none.clone())),
        ("end".into(), HostItem::Function(none)),
        ("palette".into(), HostItem::Function(record("palette", 0))),
        ("paletteShow".into(), HostItem::Function(show)),
        ("paletteUpdate".into(), HostItem::Function(record("paletteUpdate", 1))),
        ("paletteHide".into(), HostItem::Function(record("paletteHide", 0))),
        ("paletteClose".into(), HostItem::Function(record("paletteClose", 0))),
        ("paletteEvent".into(), HostItem::Function(event)),
        ("paletteTake".into(), HostItem::Function(take)),
        ("palettePending".into(), HostItem::Function(pending)),
        ("paletteDraw".into(), HostItem::Function(draw)),
    ];
    r.define_script_ui(items).unwrap();
    (r, calls)
}

fn palette_event(palette: f64, event: Data) -> Data {
    let Data::Object(mut fields) = event else { return Data::Null };
    fields.push(("palette".into(), Data::Number(palette)));
    Data::Object(fields)
}

fn names(calls: &Calls) -> Vec<String> {
    calls.borrow().iter().map(|(n, _)| n.clone()).collect()
}

#[test]
fn a_palette_s_show_returns_at_once_and_its_events_run_its_handlers() {
    let (mut r, calls) = palette_realm(vec![palette_event(1.0, click(2)), palette_event(1.0, change(3, Data::String("typed".into())))]);
    let made = r
        .run(
            "var p = new Window('palette', 'Tools'); var label = p.add('statictext', undefined, 'idle'); \
             var b = p.add('button', undefined, 'Go'); var t = p.add('edittext', undefined, ''); var log = []; \
             b.onClick = function () { log.push('click'); label.text = 'clicked'; }; \
             t.onChange = function () { log.push('change ' + t.text); }; String(p.show())",
        )
        .unwrap();
    assert_eq!(made, JsValue::String("undefined".into()), "show() gives undefined without waiting");
    assert_eq!(names(&calls), ["palette", "paletteShow", "paletteUpdate"]);
    r.run("Window.__vcPaletteEvent(); Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("log.join('|') + '|' + label.text").unwrap(), JsValue::String("click|change typed|clicked".into()));
    let updates = |calls: &Calls| calls.borrow().iter().filter(|(n, id)| n == "paletteUpdate" && *id == 1.0).count();
    assert_eq!(updates(&calls), 1, "the handlers give the host nothing");
    r.refresh_script_ui().unwrap();
    assert_eq!(updates(&calls), 2, "the refresh after the run gives the host the new controls");
    assert_eq!(r.run("Window.__vcPaletteEvent(); 'nothing'").unwrap(), JsValue::String("nothing".into()), "no event left: nothing runs");
}

#[test]
fn a_palette_click_runs_no_handler_once_its_button_was_taken_out_of_the_palette() {
    // The button's onClick getter takes it out of the palette and gives a function.
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var log = []; \
         Object.defineProperty(b, 'onClick', {get: function () { p.remove(b); return function () { log.push('ran'); }; }}); p.show();",
    )
    .unwrap();
    assert_eq!(r.run("Window.__vcPaletteEvent(); log.join()").unwrap(), JsValue::String("".into()), "the getter's function does not run");
    // A capturing listener on the palette takes the button out before the button's own turn.
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var log = []; \
         b.onClick = function () { log.push('click'); }; b.addEventListener('click', function () { log.push('listener'); }); \
         p.addEventListener('click', function () { log.push('capture'); p.remove(b); }, true); p.show();",
    )
    .unwrap();
    assert_eq!(r.run("Window.__vcPaletteEvent(); log.join()").unwrap(), JsValue::String("capture".into()));
}

#[test]
fn a_palette_click_is_dropped_when_a_getter_read_for_it_disables_its_button_or_a_group_above() {
    for disable in ["b.enabled = false;", "g.enabled = false;", "g.visible = false;"] {
        let (mut r, _) = palette_realm(vec![palette_event(1.0, click(3))]);
        r.run(&format!(
            "var armed = false, log = []; var p = new Window('palette'); var label = p.add('statictext', undefined, 'L'); \
             var g = p.add('group'); var b = g.add('button', undefined, 'Go'); b.onClick = function () {{ log.push('click'); }}; \
             Object.defineProperty(label, 'text', {{get: function () {{ if (armed) {{ armed = false; {disable} }} return 'L'; }}}}); \
             p.show(); armed = true;"
        ))
        .unwrap();
        assert_eq!(r.run("Window.__vcPaletteEvent(); log.join()").unwrap(), JsValue::String("".into()), "{disable}");
    }
}

#[test]
fn a_palette_click_is_dropped_when_a_getter_read_after_its_button_disables_the_button_or_a_group_above() {
    for disable in ["b.enabled = false;", "g.enabled = false;", "g.visible = false;"] {
        let (mut r, _) = palette_realm(vec![palette_event(1.0, click(2))]);
        r.run(&format!(
            "var armed = false, log = []; var p = new Window('palette'); \
             var g = p.add('group'); var b = g.add('button', undefined, 'Go'); b.onClick = function () {{ log.push('click'); }}; \
             var label = p.add('statictext', undefined, 'L'); \
             Object.defineProperty(label, 'text', {{get: function () {{ if (armed) {{ armed = false; {disable} }} return 'L'; }}}}); \
             p.show(); armed = true;"
        ))
        .unwrap();
        assert_eq!(r.run("Window.__vcPaletteEvent(); log.join()").unwrap(), JsValue::String("".into()), "{disable}");
    }
    // A getter that gives the button's state, and disables it while it says the button is visible.
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(2))]);
    r.run(
        "var armed = false, log = []; var p = new Window('palette'); var g = p.add('group'); var b = g.add('button', undefined, 'Go'); \
         b.onClick = function () { log.push('click'); }; p.add('statictext', undefined, 'L'); p.show(); \
         Object.defineProperty(b, 'visible', {get: function () { b.enabled = false; return true; }}); b.enabled = true;",
    )
    .unwrap();
    assert_eq!(r.run("Window.__vcPaletteEvent(); log.join()").unwrap(), JsValue::String("".into()));
    // Without a getter that disables anything, the same click runs its handler.
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(2))]);
    r.run(
        "var log = []; var p = new Window('palette'); var g = p.add('group'); var b = g.add('button', undefined, 'Go'); \
         b.onClick = function () { log.push('click'); }; p.add('statictext', undefined, 'L'); p.show();",
    )
    .unwrap();
    assert_eq!(r.run("Window.__vcPaletteEvent(); log.join()").unwrap(), JsValue::String("click".into()));
}

#[test]
fn a_palette_list_change_throws_when_an_item_s_text_comes_from_a_getter() {
    let (mut r, _) = palette_realm(vec![seen_list_change(0.0), seen_list_change(0.0)]);
    // The first item's getter gives `label`, which the second item's getter changes after the
    // first was compared.
    r.run(
        "var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; var label = 'a', armed = false; \
         l.onChange = function () { got.push(String(l.selection)); }; \
         Object.defineProperty(l.items[0], 'text', {get: function () { return label; }}); \
         Object.defineProperty(l.items[1], 'text', {get: function () { if (armed) { label = 'z'; } return 'b'; }}); \
         p.show();",
    )
    .unwrap();
    for arm in ["false", "true"] {
        let e = r.run(&format!("armed = {arm}; label = 'a'; try {{ Window.__vcPaletteEvent(); 'none'; }} catch (e) {{ e.message; }}")).unwrap();
        assert_eq!(e, JsValue::String("a palette's list changed before the person's choice was taken".into()), "armed {arm}");
    }
    assert_eq!(r.run("got.join()").unwrap(), JsValue::String("".into()));
}

#[test]
fn update_asks_the_host_once_more_after_a_handler_s_exception() {
    let (mut r, calls) = palette_realm_with(Vec::new(), vec![palette_event(1.0, click(1))], Vec::new());
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); b.onClick = function () { throw new Error('broken'); }; p.show();",
    )
    .unwrap();
    let thrown = r.run("try { p.update(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(thrown, JsValue::String("broken".into()));
    let asked: Vec<String> = names(&calls).into_iter().filter(|n| n == "palettePending" || n == "paletteTake").collect();
    assert_eq!(asked, ["palettePending", "paletteTake", "palettePending"], "the host learns the event's handlers ended");
}

#[test]
fn closing_a_palette_runs_on_close_which_can_keep_it_open() {
    let (mut r, calls) = palette_realm(vec![palette_event(1.0, close()), palette_event(1.0, close()), palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var clicks = 0; b.onClick = function () { clicks++; }; \
         var asked = 0; p.onClose = function () { asked++; p.close(); return asked > 1; }; p.show();",
    )
    .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert!(!names(&calls).contains(&"paletteClose".to_string()), "the first onClose kept it open");
    assert_eq!(r.run("p.visible").unwrap(), JsValue::Bool(true), "a palette onClose kept open stays visible");
    r.run("Window.__vcPaletteEvent(); Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("[asked, clicks].join()").unwrap(), JsValue::String("2,0".into()), "a close inside onClose does not run it again");
    assert_eq!(r.run("p.visible").unwrap(), JsValue::Bool(false), "a closed palette is not visible");
    assert_eq!(calls.borrow().iter().filter(|(n, _)| n == "paletteClose").count(), 1);
    assert!(calls.borrow().contains(&("paletteClose".into(), 1.0)));
}

fn count(calls: &Calls, name: &str) -> usize {
    calls.borrow().iter().filter(|(n, _)| n == name).count()
}

#[test]
fn update_in_the_script_s_own_code_gives_the_controls_only_when_the_host_draws_the_palette() {
    let (mut r, calls) = palette_realm_with(Vec::new(), Vec::new(), vec![true, false, false, true]);
    r.start(
        "var p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 4); p.show(); \
         for (var k = 1; k <= 4; k++) { bar.value = k; p.update(); }",
    )
    .unwrap();
    while r.advance(1_000_000).unwrap() == Progress::Paused {}
    assert_eq!(count(&calls, "paletteDraw"), 4, "each update() asks whether the palette is drawn");
    assert_eq!(count(&calls, "paletteUpdate"), 1 + 2, "show(), then only the update() calls the host draws");
}

#[test]
fn update_in_a_handler_gives_the_controls_each_time_the_host_draws_the_palette() {
    let (mut r, calls) = palette_realm_with(vec![palette_event(1.0, click(2))], Vec::new(), vec![true, false, true]);
    r.run(
        "var p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 3); var b = p.add('button', undefined, 'Go'); \
         b.onClick = function () { for (var k = 1; k <= 3; k++) { bar.value = k; p.update(); } }; p.show();",
    )
    .unwrap();
    let before = count(&calls, "paletteUpdate");
    r.start("Window.__vcPaletteEvent();").unwrap();
    while r.advance(1_000_000).unwrap() == Progress::Paused {}
    assert_eq!(count(&calls, "paletteDraw"), 3, "each update() in the handler asks whether the palette is drawn");
    assert_eq!(count(&calls, "paletteUpdate") - before, 2, "only the update() calls the host draws give the controls");
}

#[test]
fn update_in_a_handler_that_an_update_runs_does_not_ask_to_draw_the_palette() {
    let (mut r, calls) = palette_realm_with(Vec::new(), vec![palette_event(1.0, click(1))], vec![true; 3]);
    r.start(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var clicks = 0; \
         b.onClick = function () { clicks++; p.update(); p.update(); }; p.show(); p.update(); clicks",
    )
    .unwrap();
    let mut out = r.advance(1_000_000).unwrap();
    while out == Progress::Paused {
        out = r.advance(1_000_000).unwrap();
    }
    assert_eq!(out, Progress::Done(JsValue::Number(1.0)));
    assert_eq!(count(&calls, "paletteDraw"), 1, "only the script's own update() asks");
}

#[test]
fn update_hands_a_waiting_click_to_the_palette_so_a_cancel_button_stops_a_loop() {
    let (mut r, calls) = palette_realm_with(Vec::new(), vec![palette_event(1.0, click(2))], Vec::new());
    let done = r
        .run(
            "var p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 100); \
             var cancel = p.add('button', undefined, 'Cancel'); var stopped = false; \
             cancel.onClick = function () { stopped = true; }; p.show(); \
             var k = 0; while (!stopped && k < 100) { k++; bar.value = k; p.update(); } k + ':' + stopped",
        )
        .unwrap();
    assert_eq!(done, JsValue::String("1:true".into()), "the first update() runs the click's onClick");
    assert_eq!(count(&calls, "paletteTake"), 1, "update() takes events while one waits");
    assert!(count(&calls, "palettePending") >= 2, "update() asks again after each event");
    let order = names(&calls);
    let take = order.iter().position(|n| n == "paletteTake");
    let last_update = order.iter().rposition(|n| n == "paletteUpdate");
    assert!(take.zip(last_update).is_some_and(|(t, u)| u < t), "the host gets the controls before the event is taken");
}

#[test]
fn an_update_a_getter_calls_while_a_click_waits_leaves_the_click_to_the_update_taking_it() {
    let (mut r, calls) = palette_realm_with(Vec::new(), vec![palette_event(1.0, click(1))], Vec::new());
    let done = r
        .run(
            "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var clicks = 0; var reads = 0; var armed = false; \
             b.onClick = function () { clicks++; }; \
             Object.defineProperty(p, 'text', {get: function () { if (armed) { reads++; p.update(); } return 'P'; }}); \
             p.show(); armed = true; p.update(); clicks + ':' + (reads > 0)",
        )
        .unwrap();
    assert_eq!(done, JsValue::String("1:true".into()), "the getter's update() runs, and the click's onClick runs once");
    assert_eq!(count(&calls, "paletteTake"), 1);
}

#[test]
fn update_throws_for_a_window_that_is_not_showing() {
    let (mut r, _, _) = realm(vec![click(12)]);
    let source = format!(
        "{FORM} var before = 'none'; try {{ w.update(); }} catch (e) {{ before = e.message; }} var during = 'none'; \
         ok.onClick = function () {{ w.update(); during = 'ran'; w.close(1); }}; [w.show(), before, during].join('|')"
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("1|update: the window is not showing|ran".into()));
    let (mut r, _) = palette_realm(Vec::new());
    let hidden = r
        .run(
            "var p = new Window('palette'); var log = []; try { p.update(); } catch (e) { log.push('before show'); } \
             p.show(); p.update(); p.hide(); try { p.update(); } catch (e) { log.push('hidden'); } log.join()",
        )
        .unwrap();
    assert_eq!(hidden, JsValue::String("before show,hidden".into()));
}

#[test]
fn update_on_a_showing_dialog_its_group_or_its_panel_runs_in_a_handler() {
    let (mut r, _, _) = realm(vec![click(12)]);
    let source = format!(
        "{FORM} var done = 'none'; ok.onClick = function () {{ bar.value = 7; w.update(); g.update(); p.update(); done = 'ran'; w.close(1); }}; \
         [w.show(), done].join('|')"
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("1|ran".into()));
}

#[test]
fn update_follows_whether_the_host_shows_a_palette_not_its_visible_property() {
    let (mut r, calls) = palette_realm_with(Vec::new(), Vec::new(), vec![true; 4]);
    r.run("var p = new Window('palette'); var g = p.add('group'); var b = g.add('button', undefined, 'Go'); p.show();").unwrap();
    let before = count(&calls, "paletteUpdate");
    r.start(
        "var log = []; p.visible = false; p.update(); g.update(); log.push('shown'); \
         p.hide(); p.visible = true; try { p.update(); } catch (e) { log.push('hidden'); } \
         try { b.update(); } catch (e) { log.push(e.name); } log.join()",
    )
    .unwrap();
    let log = loop {
        if let Progress::Done(v) = r.advance(1_000_000).unwrap() {
            break v;
        }
    };
    assert_eq!(log, JsValue::String("shown,hidden,TypeError".into()));
    assert_eq!(count(&calls, "paletteUpdate") - before, 2, "the palette and its group each give the host the controls while it shows");
}

#[test]
fn a_palette_list_change_after_its_items_changed_throws() {
    let seen = |index: f64| {
        let Data::Object(mut fields) = palette_event(1.0, change(1, Data::Number(index))) else { return Data::Null };
        fields.push(("items".into(), Data::Array(vec![Data::String("a".into()), Data::String("b".into())])));
        // The two items the list was made with.
        fields.push(("revision".into(), Data::Number(2.0)));
        Data::Object(fields)
    };
    let (mut r, _) = palette_realm(vec![seen(1.0), seen(1.0), seen(1.0), seen(1.0)]);
    r.run("var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; l.onChange = function () { got.push(String(l.selection)); }; p.show();")
        .unwrap();
    r.run("Window.__vcPaletteEvent(); l.removeAll(); l.add('item', 'c'); l.add('item', 'd');").unwrap();
    let message = "a palette's list changed before the person's choice was taken";
    let e = r.run("try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String(message.into()), "the same number of items, other texts");
    r.run("l.removeAll(); l.add('item', 'a');").unwrap();
    let e = r.run("try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String(message.into()), "fewer items");
    r.run("l.removeAll(); l.add('item', 'a'); l.add('item', 'b');").unwrap();
    let e = r.run("try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String(message.into()), "new items with the same texts");
    assert_eq!(r.run("got.join()").unwrap(), JsValue::String("b".into()));
}

/// A palette list change as the host gives it: the item index, the items the person saw (`a` and
/// `b`) and the revision of a list made with those two items.
fn seen_list_change(index: f64) -> Data {
    let Data::Object(mut fields) = palette_event(1.0, change(1, Data::Number(index))) else { return Data::Null };
    fields.push(("items".into(), Data::Array(vec![Data::String("a".into()), Data::String("b".into())])));
    fields.push(("revision".into(), Data::Number(2.0)));
    Data::Object(fields)
}

#[test]
fn a_palette_list_change_after_an_item_s_text_changed_throws() {
    let (mut r, _) = palette_realm(vec![seen_list_change(1.0)]);
    r.run("var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; l.onChange = function () { got.push(String(l.selection)); }; p.show();")
        .unwrap();
    r.run("l.items[1].text = 'z';").unwrap();
    let e = r.run("try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String("a palette's list changed before the person's choice was taken".into()), "the same items, one with another text");
    assert_eq!(r.run("got.join()").unwrap(), JsValue::String("".into()));
}

#[test]
fn a_palette_list_change_throws_when_an_item_s_text_getter_replaces_the_items() {
    let (mut r, _) = palette_realm(vec![seen_list_change(1.0)]);
    // The event reads the first item's text twice: for the palette's description, then to compare
    // it with the items the person saw. The second read turns the getter back into a plain text and
    // replaces the items with ones of the same texts, so only the list's revision tells them apart.
    r.run(
        "var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; \
         l.onChange = function () { got.push(String(l.selection)); }; var reads = -1; var first = l.items[0]; \
         Object.defineProperty(first, 'text', {configurable: true, get: function () { if (reads >= 0 && ++reads == 2) { \
         Object.defineProperty(first, 'text', {value: 'a', writable: true, enumerable: true, configurable: true}); \
         l.removeAll(); l.add('item', 'a'); l.add('item', 'b'); } return 'a'; }}); \
         p.show();",
    )
    .unwrap();
    let e = r.run("reads = 0; try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String("a palette's list changed before the person's choice was taken".into()));
    assert_eq!(r.run("[reads, got.join()].join()").unwrap(), JsValue::String("2,".into()));
}

#[test]
fn a_palette_event_finds_its_control_by_its_id() {
    let of = |id: usize, element: f64| {
        let Data::Object(mut fields) = palette_event(1.0, click(id)) else { return Data::Null };
        fields.push(("element".into(), Data::Number(element)));
        Data::Object(fields)
    };
    // The palette is element 1, the group 2 and the button 3. The host's indexes are stale: 1 is
    // the group, and after the group is removed, 2 is past the end.
    let (mut r, _) = palette_realm(vec![of(1, 3.0), of(2, 3.0), of(1, 99.0)]);
    r.run("var p = new Window('palette'); var g = p.add('group'); var b = p.add('button', undefined, 'Go'); var clicks = 0; b.onClick = function () { clicks++; }; p.show();")
        .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("clicks").unwrap(), JsValue::Number(1.0), "the click reaches the control with its id");
    r.run("p.remove(g); Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("clicks").unwrap(), JsValue::Number(2.0), "the click follows the control after a control before it is removed");
    let e = r.run("try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String("a palette event names a control the palette no longer holds".into()), "no control with the id");
    assert_eq!(r.run("clicks").unwrap(), JsValue::Number(2.0));
}

#[test]
fn a_palette_click_on_a_button_a_getter_removed_runs_no_handler_and_throws() {
    // The palette is element 1, the label 2 and the button 3.
    let Data::Object(mut fields) = palette_event(1.0, click(2)) else { panic!("an event is an object") };
    fields.push(("element".into(), Data::Number(3.0)));
    let (mut r, _) = palette_realm(vec![Data::Object(fields)]);
    r.run(
        "var p = new Window('palette'); var label = p.add('statictext', undefined, 'idle'); var b = p.add('button', undefined, 'Go'); \
         var clicks = 0; b.onClick = function () { clicks++; }; var armed = false; \
         Object.defineProperty(label, 'text', {get: function () { if (armed) { armed = false; p.remove(b); } return 'idle'; }}); p.show();",
    )
    .unwrap();
    // The event reads the label's text for the palette's description, which removes the button.
    let given = r.run("armed = true; try { Window.__vcPaletteEvent(); 'given'; } catch (e) { e.message; }").unwrap();
    assert_eq!(given, JsValue::String("a palette event names a control the palette no longer holds".into()));
    assert_eq!(r.run("clicks").unwrap(), JsValue::Number(0.0), "the removed button's handler does not run");
}

#[test]
fn a_palette_event_does_not_run_a_handler_once_a_getter_closed_the_palette() {
    let (mut r, calls) = palette_realm(vec![palette_event(1.0, click(2))]);
    r.run(
        "var p = new Window('palette'); var label = p.add('statictext', undefined, 'idle'); var b = p.add('button', undefined, 'Go'); \
         var clicks = 0; b.onClick = function () { clicks++; }; var armed = false; \
         Object.defineProperty(label, 'text', {get: function () { if (armed) { armed = false; p.close(); } return 'idle'; }}); p.show();",
    )
    .unwrap();
    // The event reads the label's text for the palette's description, which closes the palette.
    r.run("armed = true; Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("clicks").unwrap(), JsValue::Number(0.0), "the click is not given to a closed palette");
    assert!(calls.borrow().contains(&("paletteClose".into(), 1.0)));
}

#[test]
fn a_palette_event_runs_no_more_listeners_once_one_closed_the_palette() {
    let (mut r, calls) = palette_realm(vec![palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var later = 0; \
         b.addEventListener('click', function () { p.close(); }); b.addEventListener('click', function () { later++; }); \
         p.addEventListener('click', function () { later++; }); p.show();",
    )
    .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert!(calls.borrow().contains(&("paletteClose".into(), 1.0)));
    assert_eq!(r.run("later").unwrap(), JsValue::Number(0.0), "neither the next listener nor the palette's runs after the close");
}

#[test]
fn a_palette_list_change_does_not_run_on_change_once_an_item_s_text_getter_closed_the_palette() {
    let (mut r, _) = palette_realm(vec![seen_list_change(1.0)]);
    // The event reads the first item's text twice: for the palette's description, then to compare
    // it with the items the person saw. The second read closes the palette.
    r.run(
        "var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; \
         l.onChange = function () { got.push(String(l.selection)); }; var reads = -1; \
         Object.defineProperty(l.items[0], 'text', {get: function () { if (reads >= 0 && ++reads == 2) { p.close(); } return 'a'; }}); \
         p.show();",
    )
    .unwrap();
    let e = r.run("reads = 0; try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String("none".into()));
    assert_eq!(r.run("[reads, got.join(), String(l.selection)].join()").unwrap(), JsValue::String("2,,null".into()));
}

#[test]
fn a_palette_list_change_is_dropped_once_an_item_s_text_getter_disabled_or_hid_the_list() {
    for disable in ["l.enabled = false;", "l.visible = false;"] {
        let (mut r, _) = palette_realm(vec![seen_list_change(1.0)]);
        // The second read of the first item's text, which compares it with the items the person
        // saw, disables the list.
        r.run(&format!(
            "var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; \
             l.onChange = function () {{ got.push(String(l.selection)); }}; var reads = -1; \
             Object.defineProperty(l.items[0], 'text', {{get: function () {{ if (reads >= 0 && ++reads == 2) {{ {disable} }} return 'a'; }}}}); \
             p.show();"
        ))
        .unwrap();
        let e = r.run("reads = 0; try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
        assert_eq!(e, JsValue::String("none".into()), "{disable}");
        assert_eq!(r.run("[got.join(), String(l.selection)].join()").unwrap(), JsValue::String(",null".into()), "{disable}");
    }
}

#[test]
fn a_palette_click_does_not_turn_over_a_check_box_its_value_getter_disabled() {
    // Whichever read of `value` disables the box, the click neither sets it nor runs its handler.
    for read in 1..=4 {
        let (mut r, _) = palette_realm(vec![palette_event(1.0, click(1))]);
        r.run(&format!(
            "var p = new Window('palette'); var c = p.add('checkbox', undefined, 'On'); var clicks = 0, on = false, reads = -1; \
             Object.defineProperty(c, 'value', {{get: function () {{ if (reads >= 0 && ++reads == {read}) {{ c.enabled = false; }} return on; }}, \
             set: function (v) {{ on = v; }}}}); c.onClick = function () {{ clicks++; }}; p.show(); reads = 0;"
        ))
        .unwrap();
        r.run("Window.__vcPaletteEvent();").unwrap();
        let got = r.run(&format!("reads >= {read} ? [clicks, on].join() : 'not read'")).unwrap();
        assert!(got == JsValue::String("0,false".into()) || (read > 1 && got == JsValue::String("not read".into())), "read {read}: {got:?}");
    }
}

#[test]
fn a_hidden_palette_is_not_described_after_the_run() {
    let (mut r, calls) = palette_realm(Vec::new());
    r.run(
        "var p = new Window('palette', 'T'); p.add('button', undefined, 'Go'); p.show(); p.hide(); \
         Object.defineProperty(p, 'text', {get: function () { throw new Error('read'); }});",
    )
    .unwrap();
    let updates = |calls: &Calls| calls.borrow().iter().filter(|(n, _)| n == "paletteUpdate").count();
    let before = updates(&calls);
    r.refresh_script_ui().expect("a hidden palette's throwing title getter is not read");
    assert_eq!(updates(&calls), before, "the host is not given a hidden palette's controls");
}

#[test]
fn a_palette_a_title_getter_hides_is_not_described_after_the_run() {
    let (mut r, calls) = palette_realm(Vec::new());
    r.run(
        "var p = new Window('palette', 'T'); p.add('button', undefined, 'Go'); p.show(); var hiding = false; \
         Object.defineProperty(p, 'text', {get: function () { if (hiding) { hiding = false; p.hide(); return 'New'; } return 'T'; }});",
    )
    .unwrap();
    let updates = |calls: &Calls| calls.borrow().iter().filter(|(n, _)| n == "paletteUpdate").count();
    let before = updates(&calls);
    r.run("hiding = true;").unwrap();
    r.refresh_script_ui().expect("the refresh reads the title");
    assert_eq!(r.run("[hiding, p.visible].join()").unwrap(), JsValue::String("false,false".into()), "the getter ran and hid the palette");
    assert_eq!(updates(&calls), before, "the host keeps the controls the palette had when it was hidden");
}

#[test]
fn a_palette_event_does_not_run_a_handler_whose_getter_closed_the_palette() {
    let (mut r, calls) = palette_realm(vec![palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var clicks = 0; var reads = 0; \
         Object.defineProperty(b, 'onClick', {get: function () { reads++; p.close(); return function () { clicks++; }; }}); p.show();",
    )
    .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("[reads, clicks].join()").unwrap(), JsValue::String("1,0".into()), "the handler read from a closed palette does not run");
    assert!(calls.borrow().contains(&("paletteClose".into(), 1.0)));
}

#[test]
fn a_palette_event_does_not_run_a_handler_whose_getter_hid_the_palette() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var clicks = 0; var reads = 0; \
         Object.defineProperty(b, 'onClick', {get: function () { reads++; p.hide(); return function () { clicks++; }; }}); p.show();",
    )
    .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("[reads, clicks].join()").unwrap(), JsValue::String("1,0".into()), "the handler read from a hidden palette does not run");
}

#[test]
fn a_palette_event_does_not_run_a_handler_once_a_listener_hid_and_showed_the_palette_again() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(1))]);
    r.run(
        "var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); var clicks = 0, heard = 0; \
         p.addEventListener('click', function () { heard++; p.hide(); p.show(); }, true); \
         b.onClick = function () { clicks++; }; p.show();",
    )
    .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert_eq!(
        r.run("[heard, clicks, p.visible].join()").unwrap(),
        JsValue::String("1,0,true".into()),
        "a click the palette took before a hide is not its click after the palette shows again"
    );
}

#[test]
fn a_palette_event_does_not_run_a_handler_once_a_capturing_listener_disabled_its_group() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, click(2))]);
    r.run(
        "var p = new Window('palette'); var g = p.add('group'); var b = g.add('button', undefined, 'Go'); var clicks = 0, heard = 0; \
         g.addEventListener('click', function () { heard++; g.enabled = false; }, true); \
         b.onClick = function () { clicks++; }; p.show();",
    )
    .unwrap();
    r.run("Window.__vcPaletteEvent();").unwrap();
    assert_eq!(r.run("[heard, clicks].join()").unwrap(), JsValue::String("1,0".into()), "a control in a disabled group takes no click");
}

#[test]
fn a_palette_refresh_that_fails_reports_no_rejection() {
    let (mut r, _) = palette_realm(Vec::new());
    r.add_es2015();
    r.run(
        "var armed = false; var p = new Window('palette'); p.add('button', undefined, 'Go'); \
         Object.defineProperty(p, 'text', {get: function () { if (armed) { throw new Error('getter'); } return 'P'; }}); \
         p.show(); Promise.reject(new Error('early')); armed = true;",
    )
    .unwrap();
    assert_eq!(r.unhandled_rejection_count(), 1, "the run left the rejection unhandled");
    assert!(r.refresh_script_ui().is_err());
    assert_eq!((r.unhandled_rejections().len(), r.unhandled_rejection_count()), (0, 0), "a failed refresh reports no rejection");
}

#[test]
fn a_palette_list_change_runs_no_on_change_once_an_item_s_text_getter_removed_the_list() {
    let (mut r, _) = palette_realm(vec![seen_list_change(1.0)]);
    // The second read of the first item's text, which compares it with the items the person saw,
    // removes the list from the palette.
    r.run(
        "var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; \
         l.onChange = function () { got.push(String(l.selection)); }; var reads = -1; \
         Object.defineProperty(l.items[0], 'text', {get: function () { if (reads >= 0 && ++reads == 2) { p.remove(l); } return 'a'; }}); \
         p.show();",
    )
    .unwrap();
    let e = r.run("reads = 0; try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String("a palette event names a control the palette no longer holds".into()));
    assert_eq!(r.run("[reads, got.join(), String(l.selection)].join()").unwrap(), JsValue::String("2,,null".into()));
}

#[test]
fn a_palette_list_change_throws_when_a_later_item_s_text_getter_changes_an_earlier_item_s_text() {
    // The second read of the second item's text, which compares it with the items the person saw,
    // changes the first item's text, which that comparison already took. It also puts back a plain
    // `b` in place of its getter, so that only the first item's change can end the choice: without
    // that change, the same choice reaches `onChange`.
    for (mutate, error, got) in [(true, "a palette's list changed before the person's choice was taken", ""), (false, "none", "a")] {
        let (mut r, _) = palette_realm(vec![seen_list_change(0.0)]);
        r.run(&format!(
            "var mutate = {mutate}; var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; \
             l.onChange = function () {{ got.push(String(l.selection)); }}; var reads = -1; var second = l.items[1]; \
             Object.defineProperty(second, 'text', {{configurable: true, get: function () {{ if (reads >= 0 && ++reads == 2) {{ \
             if (mutate) {{ l.items[0].text = 'z'; }} Object.defineProperty(second, 'text', {{value: 'b', writable: true, configurable: true}}); }} \
             return 'b'; }}}}); p.show();"
        ))
        .unwrap();
        let e = r.run("reads = 0; try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
        assert_eq!(e, JsValue::String(error.into()), "mutate: {mutate}");
        assert_eq!(r.run("got.join()").unwrap(), JsValue::String(got.into()), "mutate: {mutate}");
    }
}

#[test]
fn an_add_whose_palette_update_a_getter_breaks_still_returns_the_control() {
    let (mut r, _) = palette_realm(Vec::new());
    r.run(
        "var p = new Window('palette'); var label = p.add('statictext', undefined, 'idle'); var armed = false; \
         Object.defineProperty(label, 'text', {get: function () { if (armed) { throw new Error('getter'); } return 'idle'; }}); \
         var list = p.add('listbox', undefined, ['a']); p.show();",
    )
    .unwrap();
    let added = r
        .run(
            "armed = true; var c, d, m = []; try { c = p.add('button', undefined, 'New'); } catch (e) { m.push(e.message); } \
             try { d = list.add('item', 'b'); } catch (e) { m.push(e.message); } \
             try { list.remove(0); } catch (e) { m.push(e.message); } \
             try { p.remove(c); } catch (e) { m.push(e.message); } armed = false; \
             [String(c && c.text), String(d && d.text), list.items.length, p.children.length, m.length].join()",
        )
        .unwrap();
    assert_eq!(added, JsValue::String("New,b,1,2,0".into()), "each change is made once and gives its result");
    // A later error is at its own line, not at the getter's.
    let e = r.run("armed = true;\np.add('button', undefined, 'Other');\narmed = false;\nthrow new Error('later');").unwrap_err();
    assert_eq!((e.message.contains("later"), e.line), (true, 4), "{e:?}");
}

#[test]
fn promise_jobs_a_palette_getter_queues_while_the_palette_is_refreshed_run() {
    let (mut r, calls) = palette_realm(Vec::new());
    r.add_es2015();
    r.run(
        "var ran = 0, armed = false; var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); \
         Object.defineProperty(p, 'text', {get: function () { if (armed) { armed = false; \
         Promise.resolve().then(function () { ran++; b.text = 'Done'; }); Promise.reject(new Error('late')); } return 'P'; }}); \
         p.show(); armed = true;",
    )
    .unwrap();
    let before = count(&calls, "paletteUpdate");
    r.refresh_script_ui().unwrap();
    assert_eq!(count(&calls, "paletteUpdate") - before, 2, "the host gets the controls again after the jobs ran");
    assert_eq!(r.unhandled_rejections().len(), 1, "the job's rejection is the run's");
    assert_eq!(r.run("[ran, b.text].join()").unwrap(), JsValue::String("1,Done".into()), "the job the getter queued ran with the refresh");
}

#[test]
fn a_run_s_rejection_that_a_palette_getter_handles_during_the_refresh_is_not_reported() {
    let (mut r, _) = palette_realm(Vec::new());
    r.add_es2015();
    r.run(
        "var armed = false, caught = 0; var p = new Window('palette'); p.add('button', undefined, 'Go'); \
         Object.defineProperty(p, 'text', {get: function () { if (armed) { armed = false; \
         early.catch(function () { caught++; }); } return 'P'; }}); \
         p.show(); var early = Promise.reject(new Error('early')); armed = true;",
    )
    .unwrap();
    assert_eq!((r.unhandled_rejections().len(), r.unhandled_rejection_count()), (1, 1), "the run left the rejection unhandled");
    r.refresh_script_ui().unwrap();
    assert_eq!((r.unhandled_rejections().len(), r.unhandled_rejection_count()), (0, 0), "the getter gave it a handler");
}

#[test]
fn a_rejection_a_palette_getter_makes_while_a_failed_run_is_refreshed_is_not_reported() {
    let (mut r, _) = palette_realm(Vec::new());
    r.add_es2015();
    r.run(
        "var armed = false; var p = new Window('palette'); p.add('button', undefined, 'Go'); \
         Object.defineProperty(p, 'text', {get: function () { if (armed) { armed = false; \
         Promise.reject('late'); } return 'P'; }}); p.show();",
    )
    .unwrap();
    assert!(r.run("armed = true; throw new Error('failed');").is_err());
    r.refresh_script_ui_after_error();
    assert_eq!((r.unhandled_rejections().len(), r.unhandled_rejection_count()), (0, 0), "a failed run reports no rejection");
}

#[test]
fn promise_jobs_a_palette_getter_queues_on_every_refresh_run_without_another_refresh() {
    let (mut r, calls) = palette_realm(Vec::new());
    r.add_es2015();
    r.run(
        "var n = 0, reads = 0; var p = new Window('palette'); p.add('button', undefined, 'Go'); p.show(); \
         Object.defineProperty(p, 'text', {get: function () { reads++; \
         Promise.resolve().then(function () { n++; }); return 'Title'; }});",
    )
    .unwrap();
    let before = count(&calls, "paletteUpdate");
    r.refresh_script_ui().unwrap();
    assert_eq!(count(&calls, "paletteUpdate") - before, 2, "the host gets the controls again once after the jobs run");
    assert_eq!(r.run("reads > 0 && n === reads").unwrap(), JsValue::Bool(true), "every getter read's job runs before the refresh returns");
}

#[test]
fn promise_jobs_a_palette_getter_queues_during_refresh_leave_waiting_clicks_queued() {
    let (mut r, calls) = palette_realm_with(Vec::new(), vec![palette_event(1.0, click(1))], Vec::new());
    r.add_es2015();
    r.run(
        "var clicks = 0, jobs = 0, armed = false; var p = new Window('palette'); var b = p.add('button', undefined, 'Go'); \
         b.onClick = function () { clicks++; }; \
         Object.defineProperty(p, 'text', {get: function () { if (armed) { \
         Promise.resolve().then(function () { jobs++; p.update(); }); } return 'P'; }}); \
         p.show(); armed = true;",
    )
    .unwrap();
    r.refresh_script_ui().unwrap();
    assert_eq!(count(&calls, "paletteTake"), 0, "the refresh leaves the waiting click queued");
    assert_eq!(r.run("jobs > 0 && clicks === 0").unwrap(), JsValue::Bool(true), "the promise jobs run without dispatching the click");
    assert_eq!(r.run("armed = false; p.update(); clicks").unwrap(), JsValue::Number(1.0), "a later update takes the waiting click");
    assert_eq!(count(&calls, "paletteTake"), 1, "the refresh restores the event-taking guard");
}

#[test]
fn an_object_on_close_throws_stays_whole_while_the_close_ends() {
    let (mut r, _) = palette_realm(vec![palette_event(1.0, close())]);
    r.run("var p = new Window('palette'); p.add('button', undefined, 'Go'); p.onClose = function () { throw {tag: 'kept'}; }; p.show();").unwrap();
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(true));
    let thrown = r.run("try { Window.__vcPaletteEvent(); 'none'; } catch (e) { String(e.tag); }");
    crate::interp::COLLECT_ON_RESERVE.with(|c| c.set(false));
    assert_eq!(thrown.unwrap(), JsValue::String("kept".into()));
}

#[test]
fn a_palette_list_change_is_dropped_once_an_item_s_text_getter_closed_the_palette_and_on_close_changed_the_list() {
    let (mut r, _) = palette_realm(vec![seen_list_change(1.0)]);
    // The second read of the first item's text closes the palette, and its `onClose` adds an item.
    r.run(
        "var p = new Window('palette'); var l = p.add('listbox', undefined, ['a', 'b']); var got = []; \
         l.onChange = function () { got.push(String(l.selection)); }; var reads = -1; \
         p.onClose = function () { l.add('item', 'c'); }; \
         Object.defineProperty(l.items[0], 'text', {get: function () { if (reads >= 0 && ++reads == 2) { p.close(); } return 'a'; }}); \
         p.show();",
    )
    .unwrap();
    let e = r.run("reads = 0; try { Window.__vcPaletteEvent(); 'none'; } catch (e) { e.message; }").unwrap();
    assert_eq!(e, JsValue::String("none".into()), "the event for a closed palette is dropped without an error");
    assert_eq!(r.run("[reads >= 2, l.items.length, got.join(), String(l.selection)].join()").unwrap(), JsValue::String("true,3,,null".into()));
}

#[test]
fn a_palette_s_visible_follows_hide_and_show() {
    let (mut r, _) = palette_realm(Vec::new());
    let v = r
        .run("var p = new Window('palette'); p.add('button', undefined, 'Go'); p.show(); var a = p.visible; p.hide(); var b = p.visible; p.show(); [a, b, p.visible].join()")
        .unwrap();
    assert_eq!(v, JsValue::String("true,false,true".into()));
}

#[test]
fn a_close_inside_a_dialog_s_on_close_does_nothing() {
    let (mut r, seen, _) = realm(vec![close(), click(13)]);
    let source = format!(
        "{FORM} var asked = 0; w.onClose = function () {{ asked++; if (asked == 1) {{ w.close(5); return false; }} return true; }}; [w.show(), asked].join()"
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("2,2".into()), "the dialog waited for the click on Cancel");
    assert_eq!(seen.borrow().ends, vec![(2.0, true)]);
}

#[test]
fn bounds_whose_ends_add_up_past_the_largest_number_stay_finite() {
    let (mut r, seen, _) = realm(vec![close()]);
    r.run("var w = new Window('dialog'); var b = w.add('button', undefined, 'Go'); b.bounds = {x: 1e308, y: 0, width: 1e308, height: 20}; w.show()")
        .unwrap();
    let described = nodes(&seen.borrow().descriptions[0]);
    let want = Data::Array(vec![Data::Number(1e308), Data::Number(0.0), Data::Number(f64::MAX), Data::Number(20.0)]);
    assert_eq!(field(&described[1], "bounds"), &want);
}

#[test]
fn hide_keeps_the_palette_and_show_shows_it_again_with_the_same_id() {
    let (mut r, calls) = palette_realm(Vec::new());
    r.run("var p = new Window('palette'); p.add('button', undefined, 'Go'); p.show(); p.hide(); p.show();").unwrap();
    let shows: Vec<f64> = calls.borrow().iter().filter(|(n, _)| n == "paletteShow" || n == "paletteHide").map(|(_, id)| *id).collect();
    assert_eq!(shows, [1.0, 1.0, 1.0]);
}

#[test]
fn findelement_items_and_selection_follow_the_list() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var g = w.add('group'); var d = g.add('dropdownlist', undefined, [], {name: 'pick'}); \
             d.add('item', 'a'); var b = d.add('item', 'b'); d.selection = 1; var s1 = d.selection.text; b.selected = false; \
             var s2 = d.selection; d.selection = 0; d.removeAll(); [w.findElement('pick') === d, s1, s2, d.selection, d.items.length, String(b)].join()",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("true,b,,,0,b".into()));
}

#[test]
fn a_new_control_s_sizes_can_be_set_a_side_at_a_time_and_reach_the_description() {
    let (mut r, seen, _) = realm(vec![click(1)]);
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'OK'); \
        b.preferredSize.width = 100; b.minimumSize.height = 30; b.maximumSize.width = 90; w.size.height = 200; w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(1.0));
    let seen = seen.borrow();
    let first = nodes(&seen.descriptions[0]);
    let numbers = |v: &[f64]| Data::Array(v.iter().map(|n| Data::Number(*n)).collect());
    assert_eq!(field(&first[1], "size"), &numbers(&[100.0, -1.0]), "the side left alone stays to the layout");
    assert_eq!(field(&first[1], "min"), &numbers(&[-1.0, 30.0]));
    assert_eq!(field(&first[1], "max"), &numbers(&[90.0, -1.0]));
    assert_eq!(field(&first[0], "size"), &numbers(&[-1.0, 200.0]), "size takes the place of preferredSize");
}

#[test]
fn listeners_run_in_the_capture_target_and_bubbling_phases_until_one_stops() {
    let (mut r, _, _) = realm(vec![click(2)]);
    let source = "var w = new Window('dialog'); var g = w.add('group'); var b = g.add('button', undefined, 'Go'); var log = []; \
        w.addEventListener('click', function (e) { log.push('capture ' + e.eventPhase); }, true); \
        b.onClick = function () { log.push('onClick'); }; \
        b.addEventListener('click', function (e) { log.push(e.type + ' ' + (e.target === b) + ' ' + (this === b)); }); \
        g.addEventListener('click', function (e) { log.push('group ' + (e.currentTarget === g)); }); \
        w.addEventListener('click', function () { log.push('dialog'); w.close(3); }); \
        [w.show(), log.join()].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("3|capture 1,onClick,click true true,group true,dialog".into()));
    let (mut r, _, _) = realm(vec![click(1), close(), click(1), close()]);
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'OK'); var log = []; \
        function count() { log.push('count'); } b.addEventListener('click', count); b.addEventListener('click', count); \
        b.addEventListener('click', function (e) { e.stopPropagation(); }); \
        w.addEventListener('click', function () { log.push('dialog'); }); \
        w.addEventListener('show', function (e) { log.push('show ' + e.bubbles); }); \
        var first = w.show(); b.removeEventListener('click', count); var second = w.show(); [first, second, log.join()].join('|')";
    assert_eq!(
        r.run(source).unwrap(),
        JsValue::String("0|0|show false,count,show false".into()),
        "a button with a click listener does not close the dialog by itself, and the same listener is added once"
    );
    for (source, want) in [
        ("w.addEventListener('click', function () { w.close(3); })", "3"),
        ("w.addEventListener('click', function () { w.close(3); }, true)", "3"),
        ("w.addEventListener('click', function () {})", "1"),
    ] {
        let (mut r, _, _) = realm(vec![click(1)]);
        let source = format!("var w = new Window('dialog'); w.add('button', undefined, 'OK'); {source}; String(w.show())");
        assert_eq!(r.run(&source).unwrap(), JsValue::String(want.into()), "a dialog listener's close(result) decides what show() gives: {source}");
    }
    for (source, want) in [
        ("new Window('dialog').addEventListener('mouseover', function () {})", "Error addEventListener: the event mouseover is not available yet"),
        ("new Window('dialog').addEventListener('wobble', function () {})", "Error addEventListener: there is no event wobble"),
        ("new Window('dialog').addEventListener('click', 'code')", "TypeError addEventListener: give the handler as a function"),
    ] {
        let (mut r, _, _) = realm(Vec::new());
        let e = r.run(&format!("try {{ {source}; 'added' }} catch (e) {{ e.name + ' ' + e.message }}")).unwrap();
        assert_eq!(e, JsValue::String(want.into()), "{source}");
    }
}

#[test]
fn an_event_on_objects_made_to_look_like_controls_ends_with_a_type_error() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var b = new Window('dialog').add('button', undefined, 'Go'); var ran = false; \
             var f = {__vcKind: 'button'}; var g = {__vcKind: 'group'}; f.__vcParent = g; g.__vcParent = f; f.onClick = function () { ran = true; }; \
             try { b.notify.call(f, 'onClick'); 'ran' } catch (e) { e.name + ' ' + ran }",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("TypeError false".into()), "a parent cycle ends at once, not when the run's fuel is gone");
}

#[test]
fn lists_find_and_remove_items_and_take_their_items_in_the_creation_properties() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var d = w.add('dropdownlist', undefined, undefined, {items: ['a', 'b', 'c']}); \
             var x = w.add('listbox', undefined, {items: ['x'], name: 'xs'}); \
             d.selection = 2; var b = d.find('b'); d.remove('b'); d.remove(0); d.remove('zzz'); d.remove(7); \
             [d.items.length, d.items[0].text, d.selection.text, b.index, d.find('q'), x.items[0].text, x.name].join()",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("1,c,c,-1,,x,xs".into()));
    let both = r.run("try { new Window('dialog').add('listbox', undefined, ['a'], {items: ['b']}); 'made' } catch (e) { e.name }").unwrap();
    assert_eq!(both, JsValue::String("TypeError".into()));
    let freed = r
        .run(
            "var w = new Window('dialog'); var l = w.add('listbox'); for (var n = 0; n < 1024; n++) l.add('item', 'i'); \
             l.remove(0); l.add('item', 'again'); var g = w.add('group'); g.add('button', undefined, 'A'); g.add('button', undefined, 'B'); \
             g.remove('A'); g.remove(g.children[0]); w.remove(l); var m = w.add('listbox'); \
             for (var k = 0; k < 1024; k++) m.add('item', 'j'); for (var i = 0; i < 510; i++) w.add('button'); \
             [g.children.length, w.children.length, m.items.length].join()",
        )
        .unwrap();
    assert_eq!(freed, JsValue::String("0,512,1024".into()), "a removed item or control frees its place");
}

#[test]
fn a_group_takes_its_creation_properties_third() {
    let (mut r, seen, _) = realm(vec![close()]);
    let v = r
        .run(
            "var w = new Window('dialog'); var g = w.add('group', undefined, {orientation: 'column', alignChildren: 'left', name: 'g'}); \
             var p = w.add('panel', undefined, 'Title', {margins: 4}); w.show(); [g.orientation, g.alignChildren, g.name, g.text, p.text, p.margins].join()",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("column,left,g,,Title,4".into()));
    let seen = seen.borrow();
    assert_eq!(field(&nodes(&seen.descriptions[0])[1], "orientation"), &Data::String("column".into()));
}

#[test]
fn a_radio_button_turned_on_turns_off_the_others_of_its_set() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var r1 = w.add('radiobutton', undefined, 'A'); var r2 = w.add('radiobutton', undefined, 'B'); \
             var r3 = w.add('radiobutton', undefined, 'C'); w.add('statictext', undefined, 'Other'); var r4 = w.add('radiobutton', undefined, 'D'); \
             var c = w.add('checkbox', undefined, 'E'); var clicks = 0; r3.onClick = function () { clicks++; }; \
             r1.value = true; r2.value = true; var set = [r1.value, r2.value, r3.value]; r4.value = true; \
             r3.notify('onClick'); r3.notify(); c.notify('onClick'); \
             set.concat([r1.value, r2.value, r3.value, r4.value, c.value, clicks]).join()",
        )
        .unwrap();
    assert_eq!(
        v,
        JsValue::String("false,true,false,false,false,true,true,true,2".into()),
        "a radio button after another kind of control starts a new set"
    );
}

#[test]
fn a_click_on_a_radio_button_turns_off_only_the_radio_buttons_of_its_set() {
    let (mut r, _, _) = realm(vec![click(4), close()]);
    let source = "var w = new Window('dialog'); var r1 = w.add('radiobutton', undefined, 'A'); w.add('statictext', undefined, 'Other'); \
        var r2 = w.add('radiobutton', undefined, 'B'); var r3 = w.add('radiobutton', undefined, 'C'); r1.value = true; r2.value = true; \
        [w.show(), r1.value, r2.value, r3.value].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("0,true,false,true".into()));
}

#[test]
fn a_group_takes_its_creation_properties_fourth_after_an_empty_third_argument() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run("var g = new Window('dialog').add('group', undefined, undefined, {name: 'g', orientation: 'column'}); [g.name, g.orientation].join()")
        .unwrap();
    assert_eq!(v, JsValue::String("g,column".into()));
}

#[test]
fn a_capturing_listener_that_stops_a_click_keeps_the_default_button_open() {
    let (mut r, _, _) = realm(vec![click(1), close()]);
    let source = "var w = new Window('dialog'); w.add('button', undefined, 'OK'); var log = []; \
        w.addEventListener('click', function (e) { log.push('stopped'); e.stopPropagation(); }, true); [w.show(), log.join()].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("0|stopped".into()));
    let (mut r, _, _) = realm(vec![click(1)]);
    let source = "var w = new Window('dialog'); w.add('button', undefined, 'OK'); var seen = 0; \
        w.addEventListener('click', function () { seen++; }); [w.show(), seen].join()";
    assert_eq!(
        r.run(source).unwrap(),
        JsValue::String("1,1".into()),
        "a listener on the dialog that does not capture leaves the default button to close it"
    );
}

#[test]
fn listeners_are_limited_show_is_the_dialog_s_and_stop_propagation_reaches_only_running_events() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var b = w.add('button'); \
             for (var n = 0; n < 256; n++) b.addEventListener('click', function () {}); \
             var more; try { b.addEventListener('click', function () {}); more = 'added'; } catch (e) { more = e.name; } \
             var shown; try { b.addEventListener('show', function () {}); shown = 'added'; } catch (e) { shown = e.message; } \
             var kept, o = Object.freeze({}); var c = w.add('button'); c.addEventListener('click', function (e) { kept = e; }); c.notify(); \
             kept.stopPropagation.call(o); kept.stopPropagation(); kept.preventDefault(); \
             [more, shown, Object.getOwnPropertyNames(o).length, kept.cancelable].join('|')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("RangeError|addEventListener: the event show runs only on a dialog|0|false".into()));
}

#[test]
fn a_removed_control_leaves_its_dialog() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); w.add('statictext'); var g = w.add('group'); var b = g.add('button', undefined, 'Go'); var heard = 0; \
             w.addEventListener('click', function () { heard++; }, true); w.addEventListener('click', function () { heard++; }); \
             w.remove(g); b.notify('onClick'); var errors = []; \
             try { g.remove(0); } catch (e) { errors.push(e.message); } try { g.add('button'); } catch (e) { errors.push(e.message); } \
             var added = 0; try { while (true) { w.add('button'); added++; } } catch (e) {} \
             [g.parent, heard, added, errors.join(';')].join('|')",
        )
        .unwrap();
    assert_eq!(
        v,
        JsValue::String("|0|511|remove: the control was removed from its dialog;add: the control was removed from its dialog".into()),
        "a removed group's controls no longer count toward the dialog's limit and cannot be counted off it twice"
    );
}

#[test]
fn a_remove_that_runs_out_of_fuel_leaves_the_dialog_as_it_was() {
    let (mut r, _, _) = realm(Vec::new());
    r.run("var w = new Window('dialog'); var g = w.add('group'); for (var n = 0; n < 300; n++) g.add('button');").unwrap();
    let mut failed = 0;
    for fuel in 1..20_000 {
        r.set_limits(Limits { fuel, ..Limits::default() });
        if r.run("w.remove(g);").is_ok() {
            break;
        }
        r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
        let state = r.run("[w.children.length, g.parent === w, g.window === w, g.children[299].window === w].join()").unwrap();
        // The run may end after remove returned, with the group already removed.
        if state == JsValue::String("0,false,false,false".into()) {
            break;
        }
        failed += 1;
        assert_eq!(state, JsValue::String("1,true,true,true".into()), "a remove that ended at fuel {fuel} changed the dialog");
    }
    assert!(failed > 300, "the runs ended inside remove's walk of the group ({failed})");
    r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
    let v = r
        .run(
            "var added = 0; try { while (true) { w.add('button'); added++; } } catch (e) {} [w.children.length, g.parent, g.window, added].join('|')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("512|||512".into()), "the removed group's controls are counted off the dialog once");
}

/// Runs `op` after `setup` with each heap limit from the bytes `setup` left up to past what `op`
/// adds, and after each run that ended at the limit, gives `check` the realm without a limit and
/// what its host was given.
fn at_each_heap_limit(setup: &str, op: &str, check: impl Fn(&mut Realm, &RefCell<Seen>, u64)) {
    let ready = || {
        let (mut r, seen, _) = realm(vec![close(); 4]);
        r.run(setup).unwrap();
        r.collect_garbage();
        (r, seen)
    };
    let (mut r, _) = ready();
    let before = r.interp().heap.bytes;
    r.run(op).unwrap();
    let added = r.interp().heap.bytes.saturating_sub(before) as u64;
    let mut ended = 0;
    for extra in 0..added + 64 {
        let (mut r, seen) = ready();
        let limit = r.interp().heap.bytes + extra as usize;
        r.set_limits(Limits { fuel: 10_000_000, heap_bytes: limit, ..Limits::default() });
        let e = match r.run(op) {
            Ok(_) => break,
            Err(e) => e,
        };
        assert_eq!(e.kind, RunErrorKind::Limit(LimitKind::Heap), "{op} at {extra}: {e:?}");
        ended += 1;
        r.set_limits(Limits { fuel: 10_000_000, ..Limits::default() });
        check(&mut r, &seen, extra);
    }
    assert!(ended > 0, "{op} ended at the heap limit");
}

#[test]
fn an_add_or_a_remove_that_ends_at_the_heap_limit_leaves_the_dialog_as_it_was() {
    let list = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['a', 'b', 'c']); l.selection = 2;";
    for op in ["w.add('button')", "l.add('item', 'd')", "l.remove(0)", "l.removeAll()"] {
        let check = |r: &mut Realm, seen: &RefCell<Seen>, extra: u64| {
            // What the script reads, and what `show()` describes from the dialog's own arrays.
            let read = r.run("var d = []; for (var k = 0; k < l.items.length; k++) d.push(l.items[k].text); [w.children.length, d.join(' '), l.selection.index].join()");
            assert_eq!(read, Ok(JsValue::String("1,a b c,2".into())), "{op} ended at {extra} bytes and changed what the script reads");
            let at = seen.borrow().descriptions.len();
            r.run("w.show()").unwrap();
            let shown = nodes(&seen.borrow().descriptions[at]);
            let items = Data::Array(["a", "b", "c"].iter().map(|t| Data::String((*t).into())).collect());
            assert_eq!(
                (shown.len(), field(&shown[1], "items"), field(&shown[1], "selection")),
                (2, &items, &Data::Number(2.0)),
                "{op} ended at {extra} bytes and changed the dialog"
            );
        };
        at_each_heap_limit(list, op, check);
    }
    // A removeAll that ends at the limit leaves the dialog's count of items as it was, so a full
    // dialog takes no more items.
    let full =
        format!("var w = new Window('dialog'); var l = w.add('listbox', undefined, new Array({}).join('x,').split(','));", scriptui::MAX_ITEMS);
    at_each_heap_limit(&full, "l.removeAll()", |r, _, extra| {
        let more = r.run("try { l.add('item', 'y'); 'added' } catch (e) { e.name }");
        assert_eq!(more, Ok(JsValue::String("RangeError".into())), "removeAll ended at {extra} bytes and miscounted the items");
    });
}

#[test]
fn a_text_getter_that_changes_a_list_while_remove_looks_it_up_makes_remove_throw() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['a', 'b', 'c']); \
             Object.defineProperty(l.items[0], 'text', {get: function () { l.remove(1); return 'a'; }}); \
             var m; try { l.remove('c'); m = 'removed'; } catch (e) { m = e.message; } [m, l.items.length, l.items[1].text].join('|')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("remove: the list changed while the item was looked up|2|c".into()));
}

#[test]
fn a_control_a_listener_removes_while_its_click_runs_no_longer_reaches_its_containers() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var g = w.add('group'); var b = g.add('button', undefined, 'Go'); var heard = []; \
             b.addEventListener('click', function () { g.remove(b); }); \
             g.addEventListener('click', function () { heard.push('g'); }); w.addEventListener('click', function () { heard.push('w'); }); \
             b.notify('onClick'); [heard.length, b.parent, b.window].join('|')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("0||".into()));
}

#[test]
fn a_listener_removed_by_an_earlier_one_in_the_same_event_does_not_run() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var b = w.add('button'); var ran = []; function second() { ran.push(2); } \
             b.addEventListener('click', function () { ran.push(1); b.removeEventListener('click', second); }); \
             b.addEventListener('click', second); b.notify('onClick'); ran.join(',')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("1".into()));
}

#[test]
fn a_listener_removed_and_added_again_in_the_same_event_does_not_run_in_it() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var b = w.add('button'); var ran = []; var once = true; function second() { ran.push(2); } \
             b.addEventListener('click', function () { ran.push(1); if (once) { once = false; b.removeEventListener('click', second); b.addEventListener('click', second); } }); \
             b.addEventListener('click', second); b.notify('onClick'); b.notify('onClick'); ran.join(',')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("1,1,2".into()), "the second registration runs from the next event on");
}

#[test]
fn a_listener_a_capturing_container_registers_again_does_not_run_in_the_same_event() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var b = w.add('button'); var ran = []; var once = true; function own() { ran.push(2); } \
             w.addEventListener('click', function () { ran.push(1); if (once) { once = false; b.removeEventListener('click', own); b.addEventListener('click', own); } }, true); \
             b.addEventListener('click', own); b.notify('onClick'); b.notify('onClick'); ran.join(',')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("1,1,2".into()), "the new registration runs from the next event on");
}

#[test]
fn a_close_a_getter_asks_for_while_the_dialog_is_read_again_ends_show() {
    let (mut r, seen, _) = realm(vec![click(1)]);
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'Go'); var armed = false; \
        b.onClick = function () { armed = true; }; \
        Object.defineProperty(b, 'text', {get: function () { if (armed) { armed = false; w.close(7); } return 'Go'; }}); w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(7.0));
    assert_eq!(seen.borrow().ends, vec![(7.0, true)]);
}

#[test]
fn a_list_replaced_with_the_same_texts_is_described_with_a_new_revision() {
    let (mut r, seen, _) = realm(vec![click(2), close()]);
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['a', 'b']); var go = w.add('button', undefined, 'Go'); \
        go.onClick = function () { l.remove(1); l.add('item', 'b'); }; w.show()";
    r.run(source).unwrap();
    let seen = seen.borrow();
    let revision = |at: usize| field(&nodes(&seen.descriptions[at])[1], "itemsRevision").clone();
    // `open` and the first `wait` see the dialog as the person does; the second `wait` sees it after the handler.
    assert_eq!(field(&nodes(&seen.descriptions[2])[1], "items"), field(&nodes(&seen.descriptions[1])[1], "items"), "the same texts");
    assert_ne!(revision(1), revision(2), "a replacement item is not the one the person saw");
}

#[test]
fn a_selection_a_later_getter_changes_is_described_as_it_is() {
    let (mut r, seen, _) = realm(vec![click(2)]);
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['A', 'B']); var b = w.add('button', undefined, 'OK'); \
        var moved = false; Object.defineProperty(b, 'text', {get: function () { if (!moved) { moved = true; l.selection = 1; } return 'OK'; }}); w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(1.0));
    assert_eq!(field(&nodes(&seen.borrow().descriptions[0])[1], "selection"), &Data::Number(1.0), "the description shows the selection as it is");
    let (mut r, _, _) = realm(Vec::new());
    let source = "var w = new Window('dialog'); var l = w.add('listbox', undefined, ['A', 'B']); var b = w.add('button', undefined, 'OK'); \
        var reads = 0; Object.defineProperty(b, 'text', {get: function () { reads++; l.selection = reads % 2; return 'OK'; }}); \
        try { w.show(); } catch (e) { e.message }";
    assert_eq!(r.run(source).unwrap(), JsValue::String("show: a list's items or a container's controls changed while the dialog was read".into()));
}

#[test]
fn a_script_cannot_put_its_own_listener_list_on_a_control() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var b = w.add('button'); var a = []; a.length = 4000000000; \
             var m; try { Object.defineProperty(b, '__vcListeners', {value: a}); m = 'defined'; } catch (e) { m = e.name; } \
             b.notify('onClick'); m",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("TypeError".into()));
}

#[test]
fn an_object_made_to_look_like_an_element_reads_a_long_list_as_empty() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var b = w.add('button'); var a = []; a.length = 4000000000; \
             var f = {__vcKind: 'button', __vcListeners: a, __vcKids: a}; b.notify.call(f, 'onClick'); \
             b.findElement.call(f, 'x') === null",
        )
        .unwrap();
    assert_eq!(v, JsValue::Bool(true));
}

#[test]
fn remove_refuses_an_object_made_to_look_like_a_container_of_a_real_control() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var g = w.add('group'); var b = g.add('button'); var l = g.add('listbox', undefined, ['a']); \
             var f = {__vcKind: 'group', __vcWindow: w, __vcParent: w, __vcKids: [b]}; \
             var fl = {__vcKind: 'listbox', __vcWindow: w, __vcParent: w, __vcItems: l.items}; var m = []; \
             try { w.remove.call(f, 0); m.push('removed'); } catch (e) { m.push(e.name); } \
             try { l.removeAll.call(fl); m.push('removed'); } catch (e) { m.push(e.name); } \
             [m.join(','), b.parent === g, b.window === w].join('|')",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("TypeError,TypeError|true|true".into()));
}

/// The `graphics` part of node `k` of a description.
fn graphics_of(d: &Data, k: usize) -> Data {
    field(&nodes(d)[k], "graphics").clone()
}

/// The operations an element's `onDraw` drew, by their `op`.
fn ops(g: &Data) -> Vec<String> {
    match field(field(g, "drawing"), "ops") {
        Data::Array(a) => a
            .iter()
            .map(|op| match field(op, "op") {
                Data::String(s) => s.clone(),
                _ => String::new(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[test]
fn colors_and_fonts_set_on_the_graphics_object_reach_the_description() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = "var w = new Window('dialog'); var t = w.add('statictext', undefined, 'Hi'); var b = w.add('button', undefined, 'OK'); \
        var g = t.graphics; g.backgroundColor = g.newBrush(g.BrushType.SOLID_COLOR, [1, 0, 0]); \
        g.foregroundColor = g.newPen(ScriptUIGraphics.PenType.THEME_COLOR, 'text', 2); \
        g.font = ScriptUI.newFont(g.font.name, ScriptUI.FontStyle.BOLD, 20); \
        w.show(); [t.graphics === g, g.backgroundColor.color.join(), g.foregroundColor.lineWidth, g.font.style].join('|')";
    assert_eq!(r.run(source).unwrap(), JsValue::String("true|1,0,0,1|2|BOLD".into()), "a color without an opacity is opaque");
    let seen = seen.borrow();
    let g = graphics_of(&seen.descriptions[0], 1);
    let bg = field(&g, "background");
    assert_eq!(field(bg, "type"), &Data::String("solid".into()));
    assert_eq!(field(bg, "color"), &Data::Array(vec![Data::Number(1.0), Data::Number(0.0), Data::Number(0.0), Data::Number(1.0)]));
    assert_eq!(field(field(&g, "foreground"), "theme"), &Data::String("text".into()));
    assert_eq!(field(field(&g, "font"), "style"), &Data::String("BOLD".into()));
    assert_eq!(field(&g, "drawing"), &Data::Null, "no onDraw ran");
    assert_eq!(field(&nodes(&seen.descriptions[0])[2], "graphics"), &Data::Undefined, "a control whose graphics was never read describes none");
}

#[test]
fn bad_brushes_pens_fonts_and_paths_are_refused_with_errors() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var w = new Window('dialog'); var g = w.graphics; var m = []; \
             function t(f) { try { f(); m.push('ok'); } catch (e) { m.push(e.name); } } \
             t(function () { g.newBrush(g.BrushType.SOLID_COLOR, [1, 0]); }); \
             t(function () { g.newBrush(g.BrushType.SOLID_COLOR, [255, 0, 0]); }); \
             t(function () { g.newBrush(g.BrushType.SOLID_COLOR, [1, '0', 0]); }); \
             t(function () { g.newBrush(g.BrushType.SOLID_COLOR, 'red'); }); \
             t(function () { g.newBrush(7, [1, 0, 0]); }); \
             t(function () { g.newBrush(g.BrushType.THEME_COLOR, ''); }); \
             t(function () { g.newPen(g.PenType.SOLID_COLOR, [0, 0, 0], -1); }); \
             t(function () { g.backgroundColor = g.newPen(g.PenType.SOLID_COLOR, [0, 0, 0]); }); \
             t(function () { g.font = 'Arial'; }); \
             t(function () { ScriptUI.newFont('Arial', 'HEAVY', 12); }); \
             t(function () { ScriptUI.newFont('Arial', 'BOLD', 0); }); \
             t(function () { g.lineto(1, 1); }); \
             t(function () { g.rectPath(0, 0, -1, 4); }); \
             t(function () { g.moveto(NaN, 0); }); \
             t(function () { g.fillPath(g.newBrush(g.BrushType.SOLID_COLOR, [0, 0, 0])); }); \
             t(function () { g.drawImage(); }); \
             m.join()",
        )
        .unwrap();
    let want = "RangeError,RangeError,TypeError,TypeError,Error,RangeError,RangeError,TypeError,TypeError,Error,RangeError,Error,RangeError,RangeError,Error,Error";
    assert_eq!(v, JsValue::String(want.into()));
}

#[test]
fn on_draw_records_its_drawing_and_where_the_control_itself_is_drawn() {
    let (mut r, seen, _) = realm(vec![click(1)]);
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'OK'); \
        b.onDraw = function (state) { var g = this.graphics; \
          if (state.hasFocus || state.mouseOver) throw new Error('no input state'); \
          g.newPath(); g.rectPath(0, 0, 10, 10); g.fillPath(g.newBrush(g.BrushType.SOLID_COLOR, [0, 0, 1, 0.5])); \
          g.drawOSControl(); \
          g.newPath(); g.moveto(0, 0); g.lineto(5, 5); g.closePath(); g.ellipsePath(2, 2); \
          g.strokePath(g.newPen(g.PenType.SOLID_COLOR, [0, 0, 0], 1)); \
          g.drawString('Hi', g.newPen(g.PenType.SOLID_COLOR, [1, 1, 1]), 1, 2); \
          g.drawString('', g.newPen(g.PenType.SOLID_COLOR, [1, 1, 1]), 0, 0); \
        }; w.show()";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(1.0));
    let seen = seen.borrow();
    assert_eq!(seen.descriptions.len(), 2);
    for d in &seen.descriptions {
        let g = graphics_of(d, 1);
        assert_eq!(ops(&g), vec!["fill", "stroke", "text"], "the empty string drew nothing");
        assert_eq!(field(field(&g, "drawing"), "control"), &Data::Number(1.0), "the control is drawn after the fill");
        let Data::Array(all) = field(field(&g, "drawing"), "ops") else { panic!("no ops") };
        let Data::Array(path) = field(&all[1], "path") else { panic!("no path") };
        let names: Vec<&Data> = path.iter().map(|p| if let Data::Array(a) = p { &a[0] } else { &Data::Null }).collect();
        let want = ["moveto", "lineto", "close", "ellipse"].map(|s| Data::String(s.into()));
        assert_eq!(names, want.iter().collect::<Vec<_>>());
        let Data::Array(ellipse) = &path[3] else { panic!("no ellipse") };
        assert_eq!(ellipse[3], Data::Null, "an omitted width reaches to the control's edge");
    }
}

#[test]
fn a_close_path_repeated_past_the_point_limit_keeps_one_close() {
    let (mut r, seen, _) = realm(vec![click(1)]);
    let source = format!(
        "var w = new Window('dialog'); var b = w.add('button', undefined, 'OK'); \
         b.onDraw = function () {{ var g = this.graphics; g.newPath(); g.moveto(0, 0); g.lineto(5, 5); \
           for (var k = 0; k < {}; k++) g.closePath(); \
           g.strokePath(g.newPen(g.PenType.SOLID_COLOR, [0, 0, 0], 1)); }}; w.show()",
        2 * scriptui::MAX_PATH_POINTS
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::Number(1.0));
    let seen = seen.borrow();
    let g = graphics_of(&seen.descriptions[0], 1);
    let Data::Array(all) = field(field(&g, "drawing"), "ops") else { panic!("no ops") };
    let Data::Array(path) = field(&all[0], "path") else { panic!("no path") };
    let closes = path.iter().filter(|p| matches!(p, Data::Array(a) if a[0] == Data::String("close".into()))).count();
    assert_eq!(closes, 1, "closes after the first add nothing to the path");
}

#[test]
fn an_on_draw_that_throws_leaves_the_dialog_usable_and_gives_its_error() {
    let (mut r, seen, _) = realm(vec![click(1), click(2)]);
    let source = "var w = new Window('dialog'); var c = w.add('checkbox', undefined, 'A'); w.add('button', undefined, 'OK'); \
        c.onDraw = function () { this.graphics.drawOSControl(); undefinedName(); }; [w.show(), c.value].join()";
    assert_eq!(r.run(source).unwrap(), JsValue::String("1,true".into()));
    let seen = seen.borrow();
    assert_eq!(seen.descriptions.len(), 3);
    for d in seen.descriptions.iter() {
        let drawing = field(&graphics_of(d, 1), "drawing").clone();
        let Data::String(e) = field(&drawing, "error") else { panic!("no error in {drawing:?}") };
        assert!(e.contains("ReferenceError"), "{e}");
        assert_eq!(field(&drawing, "ops"), &Data::Array(Vec::new()));
    }
}

#[test]
fn on_draw_does_not_run_for_a_control_in_a_hidden_group() {
    let (mut r, _, _) = realm(vec![close()]);
    let source = "var w = new Window('dialog'); var g = w.add('group'); var b = g.add('button', undefined, 'In'); \
        var c = w.add('button', undefined, 'Out'); var m = []; g.visible = false; \
        b.onDraw = function () { m.push('in'); }; c.onDraw = function () { m.push('out'); }; w.show(); m.join()";
    let v = r.run(source).unwrap();
    let JsValue::String(s) = v else { panic!("not a string: {v:?}") };
    assert!(s.contains("out") && !s.contains("in"), "{s}");
    let (mut r, _, _) = realm(vec![close()]);
    let source = "var w = new Window('dialog'); var g = w.add('group'); var b = g.add('button', undefined, 'In'); var m = []; \
        w.onDraw = function () { g.visible = false; }; b.onDraw = function () { m.push('in'); }; w.show(); m.length";
    assert_eq!(r.run(source).unwrap(), JsValue::Number(0.0), "the dialog's onDraw hid the group before the button's ran");
}

#[test]
fn a_nested_palette_visibility_getter_cannot_draw_into_the_outer_recording() {
    let (mut r, _) = palette_realm(Vec::new());
    let result = r
        .run(
            "var inner = new Window('palette'); var outer = new Window('palette'); \
             var child = inner.add('button', undefined, 'Child'); var outerGraphics; var result; \
             inner.show(); \
             Object.defineProperty(child, 'visible', { get: function () { \
                 if (outerGraphics) { \
                     try { outerGraphics.drawOSControl(); result = 'accepted'; } \
                     catch (e) { result = e.name; } \
                 } \
                 return true; \
             } }); \
             outer.onDraw = function () { \
                 outerGraphics = this.graphics; inner.add('button', undefined, 'Another'); \
                 outerGraphics.drawOSControl(); outerGraphics = null; \
             }; outer.show(); result",
        )
        .unwrap();
    assert_eq!(result, JsValue::String("Error".into()));
}

#[test]
fn drawing_outside_on_draw_or_past_the_limits_throws() {
    let (mut r, seen, _) = realm(vec![close()]);
    let source = format!(
        "var w = new Window('dialog'); var a = w.add('button', undefined, 'A'); var b = w.add('button', undefined, 'B'); var m = []; \
         a.onDraw = function () {{ try {{ b.graphics.drawOSControl(); }} catch (e) {{ m.push(e.name); }} \
           var g = this.graphics; var brush = g.newBrush(g.BrushType.SOLID_COLOR, [0, 0, 0]); g.rectPath(0, 0, 1, 1); \
           for (var k = 0; k < {}; k++) g.fillPath(brush); }}; \
         w.show(); m.join()",
        scriptui::MAX_DRAW_OPS + 1
    );
    assert_eq!(r.run(&source).unwrap(), JsValue::String("Error,Error".into()), "onDraw ran for open and for the wait");
    let seen = seen.borrow();
    let g = graphics_of(&seen.descriptions[0], 1);
    let Data::String(e) = field(field(&g, "drawing"), "error") else { panic!("no error") };
    assert!(e.starts_with("RangeError"), "{e}");
    let (mut r, seen, _) = realm(vec![close()]);
    let source = format!(
        "var w = new Window('dialog'); var a = w.add('button', undefined, 'A'); var b = w.add('button', undefined, 'B'); \
         function fill(g, n) {{ var brush = g.newBrush(g.BrushType.SOLID_COLOR, [0, 0, 0]); g.rectPath(0, 0, 1, 1); \
           for (var k = 0; k < n; k++) g.fillPath(brush); }} \
         a.onDraw = function () {{ fill(this.graphics, {}); throw new Error('late'); }}; \
         b.onDraw = function () {{ fill(this.graphics, 1); }}; w.show()",
        scriptui::MAX_DRAW_OPS
    );
    r.run(&source).unwrap();
    let seen = seen.borrow();
    let g = graphics_of(&seen.descriptions[0], 2);
    assert_eq!(field(field(&g, "drawing"), "error"), &Data::Null, "a failed drawing does not count against the next one");
    assert_eq!(ops(&g), vec!["fill"]);
    let (mut r, _, _) = realm(Vec::new());
    let long =
        format!("var g = new Window('dialog').graphics; g.moveto(0, 0); for (var k = 0; k < {}; k++) g.lineto(k, k);", scriptui::MAX_PATH_POINTS);
    let e = r.run(&long).unwrap_err();
    assert!(e.message.contains("points"), "{e:?}");
}

#[test]
fn measure_string_grows_with_the_text_the_font_and_the_lines() {
    let (mut r, _, _) = realm(Vec::new());
    let v = r
        .run(
            "var g = new Window('dialog').graphics; var big = ScriptUI.newFont('dialog', 'REGULAR', 24); \
             var one = g.measureString('abcd'), two = g.measureString('abcd\\nabcd'), large = g.measureString('abcd', big), \
             wrapped = g.measureString('abcdefgh', undefined, 20), empty = g.measureString(''); \
             [large.width > one.width, two.height > one.height, two.width == one.width, wrapped.width <= 20, \
              wrapped.height > one.height, empty.width == 0, one[0] == one.width].join()",
        )
        .unwrap();
    assert_eq!(v, JsValue::String("true,true,true,true,true,true,true".into()));
}
