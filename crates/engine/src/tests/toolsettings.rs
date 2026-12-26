//! Tool options that persist across tool switches, documents and launches (`Prefs::tool_settings`).

use serde_json::json;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::*;

include!("support/toolsettings.rs");

/// An option set with `tool.setOption` on a tool that lent a selection tool for a Cmd-drag
/// survives the dropped press, in the tool and in the stored options. So does a Corner Radius
/// preference set while the Rounded Rectangle lends one.
#[test]
fn an_option_set_on_a_lending_tool_during_a_dropped_press_is_kept() {
    let mut s = session();
    select(&mut s, "rectangularGrid");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let cmd = Mods { cmd: true, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.lender.as_ref().map(|t| t.id()), Some("rectangularGrid"), "the press lent a selection tool");
    s.set_tool_option_cmd(&json!({"tool": "rectangularGrid", "key": "columns", "value": 9})).unwrap();
    s.drop_tool_press(v).unwrap();
    assert_eq!(s.tool_id(), "rectangularGrid", "the lending tool is back");
    assert_eq!(s.tool_options()["columns"], json!(9), "the tool keeps the set columns");
    assert_eq!(s.prefs.tool_settings["rectangularGrid"]["columns"], json!(9), "and stores them");
    select(&mut s, "roundedRectangle");
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0).with_mods(cmd), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0).with_mods(cmd), v).unwrap();
    assert_eq!(s.lender.as_ref().map(|t| t.id()), Some("roundedRectangle"), "the press lent a selection tool");
    let mut p = s.prefs.clone();
    p.corner_radius = 30.0;
    s.apply_prefs(p);
    s.drop_tool_press(v).unwrap();
    assert_eq!(s.tool_options()["cornerRadius"].as_f64(), Some(30.0), "the tool keeps the new radius");
    assert_eq!(s.prefs.corner_radius, 30.0, "the preference keeps it");
}

/// A shared Liquify brush size set through another Liquify tool during a held press survives the
/// dropped press, also when the set value equals the size the press's drag has made current.
#[test]
fn a_shared_option_set_through_another_tool_during_a_dropped_press_is_kept() {
    let mut s = session();
    select(&mut s, "warp");
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 200.0, 180.0), v).unwrap();
    let before = s.tool_options()["width"].as_f64().unwrap();
    // The press's own change to the shared size, not stored.
    s.tool.set_option("width", &json!(before + 40.0));
    let current = s.tool_options()["width"].clone();
    s.set_tool_option_cmd(&json!({"tool": "pucker", "key": "width", "value": before + 40.0})).unwrap();
    s.drop_tool_press(v).unwrap();
    assert_eq!(s.tool_options()["width"], current, "the tool keeps the size set through the other tool");
    assert_eq!(s.prefs.tool_settings["liquify"]["width"], current, "and stores it");
}

/// A Parametric Shape's kind put back brings the count of the preferences back with it, also when the count was last set
/// to the same number, or the one a key set in a drag.
#[test]
fn a_kind_put_back_keeps_its_count() {
    use crate::cmd::prefscmds::SavedPrefs;
    let v = ViewInfo::default();
    for (key, want) in [(false, 8), (true, 9)] {
        let mut s = session();
        select(&mut s, "parametricShape");
        s.set_tool_option_cmd(&json!({"key": "count", "value": 8})).unwrap();
        if key {
            s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), v).unwrap();
            s.pointer(&PointerEvent::new(PointerKind::Drag, 160.0, 100.0), v).unwrap();
            s.tool_key(ToolKey::Up, Mods::default(), v).unwrap();
        }
        let before = s.tool_options();
        assert_eq!((&before["kind"], &before["count"]), (&json!("polygon"), &json!(want)));
        let saved = SavedPrefs::of(&s);
        s.set_tool_option_cmd(&json!({"key": "kind", "value": "star"})).unwrap();
        s.set_tool_option_cmd(&json!({"key": "count", "value": 8})).unwrap();
        let was = saved.restore(&mut s).unwrap();
        s.put_back_tool_settings(&was);
        assert_eq!(s.tool_options(), before);
        let stored = &s.prefs.tool_settings["parametricShape"];
        assert_eq!((&stored["kind"], &stored["count"]), (&json!("polygon"), &json!(8)));
    }
}

/// The Fidelity an Alt smoothing drag uses on a selected path.
fn alt_smooth_fidelity(s: &mut Session) -> Option<f64> {
    use vectorcraft_tools::{Action, Mods, PointerEvent, PointerKind};
    let mods = Mods { alt: true, ..Default::default() };
    let mut sent = vec![];
    for (kind, x, y) in [(PointerKind::Down, 50.0, 150.0), (PointerKind::Drag, 150.0, 150.0), (PointerKind::Up, 250.0, 160.0)] {
        let ev = PointerEvent { mods, ..PointerEvent::new(kind, x, y) };
        sent.extend(s.with_tool_cx(ViewInfo::default(), |t, cx| t.pointer(cx, &ev)));
    }
    sent.iter().rev().find_map(|a| match a {
        Action::Exec(c, v) | Action::Preview(c, v) if c == "path.smoothRegion" => v["fidelity"].as_f64(),
        _ => None,
    })
}

/// Alt switches Pencil, Paintbrush and Blob Brush to Smooth, using Smooth Tool Options' stored Fidelity.
#[test]
fn alt_smoothing_takes_the_smooth_tools_fidelity() {
    for id in ["pencil", "paintbrush", "blobBrush"] {
        let mut s = session();
        s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        select(&mut s, "smooth");
        s.set_tool_option("fidelity", &json!(6));
        select(&mut s, id);
        if id == "pencil" {
            s.set_tool_option("altSmooth", &json!(true));
        }
        s.set_tool_option("fidelity", &json!(3));
        assert_eq!(alt_smooth_fidelity(&mut s), Some(6.0), "{id}");
        s.set_tool_option_cmd(&json!({"tool": "smooth", "key": "fidelity", "value": 9})).unwrap();
        assert_eq!(alt_smooth_fidelity(&mut s), Some(9.0), "{id}");
        assert_eq!(s.tool_options()["fidelity"], json!(3.0), "{id}");
    }
}

/// The Smoothness an Alt smoothing drag sends with `path.smoothRegion` on a selected path.
fn alt_smoothness(s: &mut Session) -> Option<f64> {
    use vectorcraft_tools::Action;
    let mods = Mods { alt: true, ..Default::default() };
    let mut sent = vec![];
    for (kind, x, y) in [(PointerKind::Down, 50.0, 150.0), (PointerKind::Drag, 150.0, 150.0), (PointerKind::Up, 250.0, 160.0)] {
        let ev = PointerEvent { mods, ..PointerEvent::new(kind, x, y) };
        sent.extend(s.with_tool_cx(ViewInfo::default(), |t, cx| t.pointer(cx, &ev)));
    }
    sent.iter().rev().find_map(|a| match a {
        Action::Exec(c, v) | Action::Preview(c, v) if c == "path.smoothRegion" => v["smoothness"].as_f64(),
        _ => None,
    })
}

/// Smooth Tool Options' Smoothness is kept with the preferences (50% until it is set), and Alt
/// smoothing with the Pencil, Paintbrush and Blob Brush uses it. A Smoothness outside 0 to 100 is
/// an error that sets nothing.
#[test]
fn the_smooth_tools_smoothness_is_kept_and_alt_smoothing_takes_it() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    select(&mut s, "smooth");
    assert_eq!(s.tool_options()["smoothness"], json!(50.0));
    for bad in [json!(-1), json!(100.5), json!("30"), json!(null)] {
        let e = s.set_tool_option_cmd(&json!({"key": "smoothness", "value": bad})).unwrap_err();
        assert_eq!(e, "tool `smooth`: `smoothness` must be a number from 0 to 100", "{bad}");
    }
    assert_eq!(s.tool_options()["smoothness"], json!(50.0));
    s.set_tool_option("smoothness", &json!(80));
    assert_eq!(s.prefs.tool_settings["smooth"]["smoothness"], json!(80.0));
    for id in ["pencil", "paintbrush", "blobBrush"] {
        select(&mut s, id);
        if id == "pencil" {
            s.set_tool_option("altSmooth", &json!(true));
        }
        assert_eq!(alt_smoothness(&mut s), Some(80.0), "{id}");
        assert!(s.tool_options().get("smoothness").is_none(), "{id} has no Smoothness of its own");
    }
    s.set_tool_option_cmd(&json!({"tool": "smooth", "key": "smoothness", "value": 10})).unwrap();
    assert_eq!(alt_smoothness(&mut s), Some(10.0), "the Blob Brush takes the new Smoothness");
    let saved = serde_json::to_string(&s.prefs).unwrap();
    let mut next = session();
    next.apply_prefs(serde_json::from_str(&saved).unwrap());
    select(&mut next, "smooth");
    assert_eq!(next.tool_options()["smoothness"], json!(10.0));
}

/// Smooth Tool Options put back are again those that Alt smoothing uses, the defaults when none were stored: with the
/// Pencil, Paintbrush and Blob Brush active, and with each of them waiting for a Cmd-drag it lent a selection tool to.
#[test]
fn smooth_options_put_back_are_those_alt_smoothing_uses() {
    use crate::cmd::prefscmds::SavedPrefs;
    let v = ViewInfo::default();
    let cmd = Mods { cmd: true, ..Default::default() };
    for id in ["pencil", "paintbrush", "blobBrush"] {
        for stored in [false, true] {
            for lent in [false, true] {
                let mut s = session();
                s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
                if stored {
                    s.set_tool_option_cmd(&json!({"tool": "smooth", "values": {"fidelity": 4, "smoothness": 30}})).unwrap();
                }
                select(&mut s, id);
                if id == "pencil" {
                    s.set_tool_option("altSmooth", &json!(true));
                }
                if lent {
                    s.pointer(&PointerEvent::new(PointerKind::Down, 400.0, 400.0).with_mods(cmd), v).unwrap();
                    assert_ne!(s.tool_id(), id, "a selection tool has the press");
                }
                let want = s.make_tool("smooth").options();
                assert_eq!(want["fidelity"] == 4.0, stored, "the stored options differ from the defaults");
                let saved = SavedPrefs::of(&s);
                s.set_tool_option_cmd(&json!({"tool": "smooth", "values": {"fidelity": 7.5, "smoothness": 90}})).unwrap();
                let was = saved.restore(&mut s).unwrap();
                s.put_back_tool_settings(&was);
                if lent {
                    s.pointer(&PointerEvent::new(PointerKind::Up, 400.0, 400.0).with_mods(cmd), v).unwrap();
                }
                assert_eq!(s.tool_id(), id);
                s.execute("select.all", &json!({})).unwrap();
                let used = (alt_smooth_fidelity(&mut s), alt_smoothness(&mut s));
                assert_eq!(used, (want["fidelity"].as_f64(), want["smoothness"].as_f64()), "{id}, stored: {stored}, lent: {lent}");
            }
        }
    }
}
