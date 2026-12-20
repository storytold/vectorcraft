//! `press_key` with the Width and Puppet Warp tools: Delete and Backspace reach the selected width
//! point or pin, and clear the selected art when the tool has nothing selected. Cmd+A while the
//! Type tool edits selects the text, not the art. Cmd+V, Cmd+A, Cmd+C and Cmd+X with the Circle tool's value box open
//! leave the art alone.

use serde_json::{Value, json};

use crate::{Backend, Headless, call_tool};

fn ok(h: &mut Headless, name: &str, args: Value) -> Value {
    let r = call_tool(h, name, &args);
    assert!(!r.is_error, "{name} {args}: {r:?}");
    serde_json::from_str(r.content[0]["text"].as_str().unwrap()).unwrap_or(Value::Null)
}

fn run(h: &mut Headless, command: &str, params: Value) -> Value {
    ok(h, "run_command", json!({"command": command, "params": params}))
}

fn exists(h: &Headless, id: u64) -> bool {
    h.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).is_some()
}

fn click(h: &mut Headless, tool: &str, x: f64, y: f64) {
    ok(h, "pointer_gesture", json!({"tool": tool, "events": [{"kind": "down", "x": x, "y": y}, {"kind": "up", "x": x, "y": y}]}));
}

/// `press_key` types a size in the Circle tool's value box after its first point: the digits, the decimal sign and the
/// letters of a unit go to the box, and Enter draws the circle. With the box closed a letter is a shortcut again.
#[test]
fn press_key_types_the_circle_tool_s_size() {
    let mut h = session();
    click(&mut h, "circle", 100.0, 100.0);
    for key in ["1", ".", "5", "i", "n"] {
        assert_eq!(ok(&mut h, "press_key", json!({"key": key}))["handledBy"], "tool", "{key}");
    }
    ok(&mut h, "press_key", json!({"key": "Enter"}));
    let st = h.session.doc().unwrap();
    let id = *st.selection.objects.first().expect("a circle is drawn and selected");
    let b = st.doc.bounds_of(&[id], false).unwrap();
    assert!((b.width() - 108.0).abs() < 1e-9 && (b.x0 - 100.0).abs() < 1e-9, "{b:?}");
    assert_eq!(ok(&mut h, "press_key", json!({"key": "n"}))["handledBy"], "tool.select");
}

/// Shift keeps a digit out of the value box and uppercases letters for units and multiplication.
#[test]
fn press_key_types_only_letters_with_shift_in_the_circle_tool_s_size() {
    let mut h = session();
    click(&mut h, "circle", 100.0, 100.0);
    let cells = |h: &mut Headless| {
        h.session
            .overlays(h.view)
            .into_iter()
            .find_map(|o| match o {
                vectorcraft_tools::Overlay::ValueBox { cells, .. } => Some(cells),
                _ => None,
            })
            .expect("the value box is open")
    };
    ok(&mut h, "press_key", json!({"key": "3", "mods": {"shift": true}}));
    assert!(!cells(&mut h)[0].typed);
    ok(&mut h, "press_key", json!({"key": "3"}));
    for _ in 0..2 {
        assert_eq!(ok(&mut h, "press_key", json!({"key": "m", "mods": {"shift": true}}))["handledBy"], "tool");
    }
    assert_eq!(cells(&mut h)[0].text, "3mm");
    assert_eq!(h.session.tool_id(), "circle");

    let mut h = session();
    click(&mut h, "circle", 100.0, 100.0);
    for key in ["2", "p"] {
        ok(&mut h, "press_key", json!({"key": key}));
    }
    ok(&mut h, "press_key", json!({"key": "x", "mods": {"shift": true}}));
    ok(&mut h, "press_key", json!({"key": "3"}));
    assert_eq!(cells(&mut h)[0].text, "2pX3");
}

fn session() -> Headless {
    let mut h = Headless::new();
    h.call("engine.execute", json!({"command": "file.new", "params": {"width": 400, "height": 400}})).unwrap();
    h
}

#[test]
fn delete_and_backspace_reach_the_width_tool() {
    for key in ["Delete", "Backspace"] {
        let mut h = session();
        let id = run(&mut h, "shape.line", json!({"x1": 100, "y1": 200, "x2": 300, "y2": 200}))["id"].as_u64().unwrap();
        run(&mut h, "stroke.set", json!({"weight": 10}));
        run(&mut h, "stroke.widthPoint.set", json!({"id": id, "t": 0.5, "left": 12, "right": 12}));
        click(&mut h, "width", 200.0, 200.0);
        let r = ok(&mut h, "press_key", json!({"key": key}));
        assert_eq!(r["handledBy"], "tool", "{key}: {r}");
        let n = h.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().appearance.stroke().unwrap().profile.clone().unwrap();
        assert_eq!(n.points.len(), 2, "{key} removed the width point");
        // With no width point selected the key clears the selected line.
        ok(&mut h, "press_key", json!({"key": key}));
        assert!(!exists(&h, id), "{key} cleared the line");
    }
}

#[test]
fn delete_and_backspace_reach_the_puppet_warp_tool() {
    for key in ["Delete", "Backspace"] {
        let mut h = session();
        let id = run(&mut h, "shape.rectangle", json!({"x": 100, "y": 100, "width": 200, "height": 100}))["id"].as_u64().unwrap();
        ok(&mut h, "select_tool", json!({"tool": "puppetWarp"}));
        let pins = |h: &Headless| h.session.tool_options()["pins"].as_array().map_or(0, Vec::len);
        click(&mut h, "puppetWarp", 112.0, 188.0);
        let n = pins(&h);
        let r = ok(&mut h, "press_key", json!({"key": key}));
        assert_eq!(r["handledBy"], "tool", "{key}: {r}");
        assert!(exists(&h, id), "{key} kept the art");
        assert_eq!(pins(&h), n - 1, "{key} removed the pin");
        ok(&mut h, "press_key", json!({"key": key}));
        assert!(!exists(&h, id), "{key} cleared the art");
    }
}

#[test]
fn cmd_a_while_the_type_tool_edits_selects_the_text() {
    let mut h = session();
    run(&mut h, "shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20}));
    let id = run(&mut h, "text.create", json!({"x": 100, "y": 100, "text": "Hello", "size": 20}))["id"].as_u64().unwrap();
    click(&mut h, "type", 102.0, 95.0);
    let r = ok(&mut h, "press_key", json!({"key": "A", "mods": {"cmd": true}}));
    assert_eq!(r["command"], "select.all");
    assert_eq!(r["result"], json!({"editing": id, "start": 0, "end": 5}));
    assert_eq!(h.session.doc().unwrap().selection.objects, [vectorcraft_doc::NodeId(id)], "the art selection stays");
}

/// While the Circle tool's value box shows a value, Cmd+A selects the typed size, so the next digit replaces it, and
/// selects no art; Cmd+C and Cmd+X fail instead of copying or cutting the selected rectangle.
#[test]
fn cmd_a_c_and_x_with_the_circle_tool_s_value_box_open() {
    let mut h = session();
    let rect = run(&mut h, "shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20}))["id"].clone();
    run(&mut h, "select.set", json!({"ids": [rect]}));
    click(&mut h, "circle", 100.0, 100.0);
    ok(&mut h, "press_key", json!({"key": "4"}));
    assert_eq!(ok(&mut h, "press_key", json!({"key": "A", "mods": {"cmd": true}}))["handledBy"], "tool");
    for key in ["C", "X"] {
        let r = call_tool(&mut h, "press_key", &json!({"key": key, "mods": {"cmd": true}}));
        assert!(r.is_error, "{key}: {r:?}");
    }
    assert_eq!(h.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 1, "the rectangle stays");
    for key in ["7", "Enter"] {
        ok(&mut h, "press_key", json!({"key": key}));
    }
    let st = h.session.doc().unwrap();
    let id = *st.selection.objects.first().expect("a circle is drawn and selected");
    let b = st.doc.bounds_of(&[id], false).unwrap();
    assert!((b.width() - 7.0).abs() < 1e-9, "the 7 replaced the selected 4: {b:?}");
}

/// With measurement labels off and nothing typed the Circle tool's value box shows no value, so Cmd+A runs the
/// document's Select All and Cmd+X cuts the selected art.
#[test]
fn cmd_a_and_x_with_no_value_shown_act_on_the_art() {
    let mut h = session();
    h.session.prefs.measurement_labels = false;
    let rect = run(&mut h, "shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20}))["id"].as_u64().unwrap();
    click(&mut h, "circle", 100.0, 100.0);
    assert!(h.session.tool_value_box_open());
    let r = ok(&mut h, "press_key", json!({"key": "A", "mods": {"cmd": true}}));
    assert_eq!(r["command"], "select.all", "{r}");
    assert_eq!(h.session.doc().unwrap().selection.objects, [vectorcraft_doc::NodeId(rect)]);
    ok(&mut h, "press_key", json!({"key": "X", "mods": {"cmd": true}}));
    assert!(!exists(&h, rect), "the rectangle was cut");
}

/// While the Circle tool's value box is open, Cmd+V fails instead of pasting objects, and the value stays.
#[test]
fn cmd_v_with_the_circle_tool_s_value_box_open() {
    let mut h = session();
    let rect = run(&mut h, "shape.rectangle", json!({"x": 300, "y": 300, "width": 20, "height": 20}))["id"].clone();
    run(&mut h, "select.set", json!({"ids": [rect]}));
    run(&mut h, "edit.copy", json!({}));
    run(&mut h, "select.set", json!({"ids": []}));
    click(&mut h, "circle", 100.0, 100.0);
    ok(&mut h, "press_key", json!({"key": "3"}));
    let pasted = call_tool(&mut h, "press_key", &json!({"key": "V", "mods": {"cmd": true}}));
    assert!(pasted.is_error, "{pasted:?}");
    assert_eq!(h.session.doc().unwrap().doc.layers[0].children().unwrap().len(), 1, "nothing is pasted");
    for key in ["0", "p", "t", "Enter"] {
        ok(&mut h, "press_key", json!({"key": key}));
    }
    let st = h.session.doc().unwrap();
    let id = *st.selection.objects.first().expect("a circle is drawn and selected");
    let b = st.doc.bounds_of(&[id], false).unwrap();
    assert!((b.width() - 30.0).abs() < 1e-9, "the typed 30 pt: {b:?}");
}

/// Enter must discard a pending circle after an external history change without an overlay read.
#[test]
fn circle_enter_discards_a_gesture_after_history_changes() {
    let count = |h: &Headless| {
        let mut n = 0;
        h.session.doc().unwrap().doc.walk(|_| n += 1);
        n
    };
    for history in ["none", "undo", "redo", "edit", "failed"] {
        for type_after in [false, true] {
            let mut h = session();
            run(&mut h, "shape.rectangle", json!({"x":20,"y":20,"width":40,"height":40}));
            if history == "redo" {
                run(&mut h, "edit.undo", json!({}));
            }
            click(&mut h, "circle", 100.0, 100.0);
            for key in ["4", "0"] {
                ok(&mut h, "press_key", json!({"key":key}));
            }
            match history {
                "undo" => {
                    run(&mut h, "edit.undo", json!({}));
                }
                "redo" => {
                    run(&mut h, "edit.redo", json!({}));
                }
                "edit" => {
                    run(&mut h, "shape.rectangle", json!({"x":30,"y":30,"width":20,"height":20}));
                }
                "failed" => {
                    assert!(
                        call_tool(&mut h, "run_command", &json!({"command":"shape.circleThroughPoints","params":{"points":[[0,0]],"diameter":0}}))
                            .is_error
                    );
                }
                _ => {}
            }
            let after_history = count(&h);
            if type_after {
                ok(&mut h, "press_key", json!({"key":"5"}));
            }
            ok(&mut h, "press_key", json!({"key":"Enter"}));
            let after = count(&h);
            assert_eq!(after, after_history + usize::from(matches!(history, "none" | "failed")), "{history}, type_after={type_after}");
            ok(&mut h, "press_key", json!({"key":"Enter"}));
            assert_eq!(count(&h), after);
        }
    }
}

/// Shortcut routing observes history before deciding whether a unit letter belongs to the draft.
#[test]
fn circle_shortcut_routing_refreshes_history_before_accepting_text() {
    for history in ["none", "undo", "redo", "edit", "failed"] {
        for query in ["route", "open", "takes", "claims", "claims_with"] {
            let mut h = session();
            run(&mut h, "shape.rectangle", json!({"x":20,"y":20,"width":40,"height":40}));
            if history == "redo" {
                run(&mut h, "edit.undo", json!({}));
            }
            click(&mut h, "circle", 100.0, 100.0);
            ok(&mut h, "press_key", json!({"key":"3"}));
            match history {
                "undo" => {
                    run(&mut h, "edit.undo", json!({}));
                }
                "redo" => {
                    run(&mut h, "edit.redo", json!({}));
                }
                "edit" => {
                    run(&mut h, "shape.rectangle", json!({"x":30,"y":30,"width":20,"height":20}));
                }
                "failed" => {
                    assert!(
                        call_tool(&mut h, "run_command", &json!({"command":"shape.circleThroughPoints","params":{"points":[[0,0]],"diameter":0}}))
                            .is_error
                    );
                }
                _ => {}
            }
            let takes_text = matches!(history, "none" | "failed");
            let claimed = match query {
                "open" => h.session.tool_value_box_open(),
                "takes" => h.session.tool_value_box_takes("m"),
                "claims" => h.session.tool_claims_key(vectorcraft_tools::ToolKey::Tab, h.view),
                "claims_with" => h.session.tool_claims_key_with(vectorcraft_tools::ToolKey::Tab, vectorcraft_tools::Mods::default(), h.view),
                _ => takes_text,
            };
            assert_eq!(claimed, takes_text, "{history}, {query}");
            let result = ok(&mut h, "press_key", json!({"key":"m"}));
            assert_eq!(result["handledBy"], if takes_text { "tool" } else { "tool.select" }, "{history}: {result}");
            assert_eq!(h.session.tool_id(), if takes_text { "circle" } else { "rectangle" });
        }
    }
}

/// An unavailable drawing layer is rejected before accepting a first point or typed measurements.
#[test]
fn circle_rejects_first_point_without_a_drawable_layer() {
    for prop in ["locked", "visible"] {
        let mut h = session();
        let layer = h.session.doc().unwrap().doc.layers[0].id;
        run(&mut h, "layer.setProps", json!({"ids":[layer.0], prop: prop == "locked"}));
        ok(&mut h, "select_tool", json!({"tool":"circle"}));
        let rejected = call_tool(&mut h, "pointer_gesture", &json!({"events":[{"kind":"down","x":100,"y":100}]}));
        assert!(rejected.is_error, "{prop}: {rejected:?}");
        assert!(!h.session.tool_busy() && !h.session.tool_value_box_open());
        h.session.tool_text("40", h.view).unwrap();
        assert!(!h.session.tool_busy());
        // Restoring the layer permits a fresh draft and one successful insertion.
        run(&mut h, "layer.setProps", json!({"ids":[layer.0], prop: prop != "locked"}));
        click(&mut h, "circle", 100.0, 100.0);
        ok(&mut h, "press_key", json!({"key":"4"}));
        ok(&mut h, "press_key", json!({"key":"0"}));
        ok(&mut h, "press_key", json!({"key":"Enter"}));
        assert!(!h.session.tool_busy());
        assert_eq!(h.session.doc().unwrap().selection.objects.len(), 1);
    }
}
