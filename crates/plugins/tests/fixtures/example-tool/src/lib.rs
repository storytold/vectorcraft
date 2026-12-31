//! Burst: an example VectorCraft tool plug-in (plug-in ABI v1, see `docs/plugins.md`).
//!
//! Its tool joins the Rectangle tool's group. A drag from the center draws a burst of rays out to
//! the pointer, the first one pointing at it; Shift turns the burst by steps of 45 degrees, and the
//! Up and Down arrow keys add and take away a ray while the button is held. Dashed guides show the
//! circle the rays reach and the one between them. A click draws nothing. With Alt held, the drag
//! draws no burst and turns the selection about the press instead, to the angle the pointer is at.
//! With no button held, a small square marks the center a press would take. It asks for `doc.write`,
//! `ui.tool` and `ui.hover` only, so it is given no objects of the document. It draws its own icon.
//! Only `serde_json` is used: no imports, no WASI.

use std::f64::consts::{FRAC_PI_4, TAU};

use serde_json::{Value, json};

const MANIFEST: &str = r#"{
  "id": "org.vectorcraft.example.burst",
  "name": "Burst",
  "version": "1.2.0",
  "kind": "tool",
  "api": 10,
  "permissions": ["doc.write", "ui.tool", "ui.hover"],
  "toolGroup": "rectangle",
  "icon": "sparkles",
  "iconSvg": "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 24 24' fill='none' stroke-width='1.5' stroke-linecap='round'><path d='M12 2.5v4M12 17.5v4M2.5 12h4M17.5 12h4' stroke='currentColor'/><path d='M5.3 5.3l2.8 2.8M15.9 15.9l2.8 2.8M18.7 5.3l-2.8 2.8M8.1 15.9l-2.8 2.8' stroke='orange'/><circle cx='12' cy='12' r='2.5' fill='teal'/></svg>",
  "author": "VectorCraft contributors",
  "description": "Draws a burst of rays from the center out; an example of a tool plug-in.",
  "params": {
    "rays": {"type": "int", "label": "Rays", "min": 3, "max": 200, "default": 12},
    "depth": {"type": "number", "label": "Depth", "min": 1, "max": 99, "default": 50}
  }
}"#;

#[unsafe(no_mangle)]
pub extern "C" fn vc_abi_version() -> u32 {
    1
}

/// `len << 32 | ptr` of the UTF-8 manifest JSON.
#[unsafe(no_mangle)]
pub extern "C" fn vc_manifest() -> u64 {
    pack(MANIFEST.as_bytes())
}

/// A block of `size` bytes the host writes the input and the parameters into. Never freed: every
/// event gets a fresh instance.
#[unsafe(no_mangle)]
pub extern "C" fn vc_alloc(size: u32) -> u32 {
    let mut block = Vec::<u8>::with_capacity(size as usize);
    let ptr = block.as_mut_ptr();
    std::mem::forget(block);
    ptr as u32
}

/// Answers one event: `{"event", "state"}` in, `{"objects", "guides"}` or `{"transform", "guides"}`
/// out for an event of a gesture and `{"guides"}` out for a hover event.
///
/// # Safety
/// The host guarantees both blocks came from `vc_alloc` and hold `*_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vc_run(input: *const u8, input_len: u32, params: *const u8, params_len: u32) -> i64 {
    // SAFETY: see the function's contract.
    let (input, params) = unsafe { (std::slice::from_raw_parts(input, input_len as usize), std::slice::from_raw_parts(params, params_len as usize)) };
    let (Ok(input), Ok(params)) = (serde_json::from_slice::<Value>(input), serde_json::from_slice::<Value>(params)) else { return -1 };
    let event = &input["event"];
    output(&if event["type"] == "hover" { center_mark(event) } else { burst(event, &params) })
}

/// The mark of a hover event: a square around the pointer, as large on the screen at every zoom. The
/// `hoverEnd` that follows the last one is answered without guides, which clears it.
fn center_mark(event: &Value) -> Value {
    let number = |v: &Value| v.as_f64().unwrap_or(0.0);
    let (x, y, r) = (number(&event["pos"][0]), number(&event["pos"][1]), number(&event["tolerance"]));
    json!({"guides": [{"points": [[x - r, y - r], [x + r, y - r], [x + r, y + r], [x - r, y + r]], "closed": true}]})
}

/// What the tool draws and shows for `event`: the whole burst as it is now, each time, or with Alt
/// held the turn of the selection.
fn burst(event: &Value, params: &Value) -> Value {
    // `moved` stays false for a click, which draws nothing.
    if event["moved"] != true {
        return json!({});
    }
    let at = |v: &Value| (v[0].as_f64().unwrap_or(0.0), v[1].as_f64().unwrap_or(0.0));
    let ((cx, cy), (x, y)) = (at(&event["press"]), at(&event["pos"]));
    let radius = (x - cx).hypot(y - cy);
    let mut angle = (y - cy).atan2(x - cx);
    if event["modifiers"]["shift"] == true {
        angle = (angle / FRAC_PI_4).round() * FRAC_PI_4;
    }
    if event["modifiers"]["alt"] == true {
        // The matrix maps the selection as it was at the press: a turn that leaves the press in place.
        let (sin, cos) = angle.sin_cos();
        return json!({
            "transform": {"matrix": [cos, sin, -sin, cos, cx - cx * cos + cy * sin, cy - cx * sin - cy * cos]},
            "guides": [{"points": [[cx, cy], [cx + radius * cos, cy + radius * sin]]}],
        });
    }
    // Up less Down since the press.
    let added = event["steps"][1].as_i64().unwrap_or(0);
    let rays = (params["rays"].as_i64().unwrap_or(12).saturating_add(added)).clamp(3, 200);
    let inner = radius * (1.0 - params["depth"].as_f64().unwrap_or(50.0) / 100.0);
    let point = |r: f64, turn: f64| json!([cx + r * (angle + turn).cos(), cy + r * (angle + turn).sin()]);
    let anchors: Vec<Value> = (0..rays * 2)
        .map(|i| {
            let r = if i % 2 == 0 { radius } else { inner };
            json!({"p": point(r, TAU * i as f64 / (rays * 2) as f64)})
        })
        .collect();
    let circle = |r: f64| {
        let points: Vec<Value> = (0..48).map(|i| point(r, TAU * f64::from(i) / 48.0)).collect();
        json!({"points": points, "closed": true, "dashed": true})
    };
    // Without `fills` and `strokes`, it takes the current fill and stroke.
    json!({
        "objects": [{"name": "Burst", "path": {"subpaths": [{"closed": true, "anchors": anchors}]}}],
        "guides": [circle(radius), circle(inner), {"points": [[cx, cy], point(radius, 0.0)]}],
    })
}

fn output(v: &Value) -> i64 {
    let Ok(bytes) = serde_json::to_vec(v) else { return -1 };
    pack(bytes.leak()) as i64
}

fn pack(bytes: &[u8]) -> u64 {
    ((bytes.len() as u64) << 32) | bytes.as_ptr() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(pos: [f64; 2], shift: bool, up: i64) -> Value {
        json!({"type": "drag", "press": [10, 20], "pos": pos, "modifiers": {"shift": shift}, "steps": [0, up], "moved": true})
    }

    fn anchors(out: &Value) -> Vec<[f64; 2]> {
        let list = out["objects"][0]["path"]["subpaths"][0]["anchors"].as_array().unwrap();
        list.iter().map(|a| [a["p"][0].as_f64().unwrap(), a["p"][1].as_f64().unwrap()]).collect()
    }

    #[test]
    fn a_drag_draws_the_rays_out_to_the_pointer() {
        let params = json!({"rays": 5, "depth": 40});
        let drawn = anchors(&burst(&event([40.0, 60.0], false, 0), &params));
        assert_eq!(drawn.len(), 10);
        assert!((drawn[0][0] - 40.0).hypot(drawn[0][1] - 60.0) < 1e-9, "the first ray points at the pointer");
        let reach = |p: &[f64; 2]| (p[0] - 10.0).hypot(p[1] - 20.0);
        assert!(drawn.iter().step_by(2).all(|p| (reach(p) - 50.0).abs() < 1e-9));
        assert!(drawn.iter().skip(1).step_by(2).all(|p| (reach(p) - 30.0).abs() < 1e-9));
        assert_eq!(anchors(&burst(&event([40.0, 60.0], false, 2), &params)).len(), 14, "Up adds rays");
        let turned = anchors(&burst(&event([40.0, 60.0], true, 0), &params));
        assert!((turned[0][0] - 10.0 - (turned[0][1] - 20.0)).abs() < 1e-9, "Shift turns by 45 degrees");
    }

    #[test]
    fn alt_turns_the_selection_about_the_press() {
        let mut down = event([10.0, 60.0], false, 0);
        down["modifiers"]["alt"] = json!(true);
        let out = burst(&down, &json!({}));
        assert!(out.get("objects").is_none(), "a transform comes without objects");
        let m: Vec<f64> = out["transform"]["matrix"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
        // The pointer is straight below the press, a quarter turn from the x axis.
        let to = |x: f64, y: f64| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]);
        let near = |(x, y): (f64, f64), at: (f64, f64)| (x - at.0).hypot(y - at.1) < 1e-9;
        assert!(near(to(10.0, 20.0), (10.0, 20.0)), "the press stays: {:?}", to(10.0, 20.0));
        assert!(near(to(30.0, 20.0), (10.0, 40.0)), "{:?}", to(30.0, 20.0));
    }

    #[test]
    fn a_hover_marks_the_pointer_until_it_leaves() {
        let mark = center_mark(&json!({"type": "hover", "pos": [10, 20], "tolerance": 2}));
        assert_eq!(mark, json!({"guides": [{"points": [[8.0, 18.0], [12.0, 18.0], [12.0, 22.0], [8.0, 22.0]], "closed": true}]}));
        assert_eq!(burst(&json!({"type": "hoverEnd", "pos": [10, 20], "tolerance": 2}), &json!({})), json!({}));
    }

    #[test]
    fn a_click_draws_nothing() {
        assert_eq!(burst(&json!({"type": "up", "press": [1, 1], "pos": [1, 1], "moved": false}), &json!({})), json!({}));
    }
}
