//! The place cursor (`file.place.queue` loads it with files): a click places the current file at
//! 100% with its top-left corner at the click, a drag places it at the dragged size (its aspect
//! kept), ←/→ and ↑/↓ cycle the files and Esc discards the current one. Each placement is one
//! `file.place`, with `showImportOptions: true` for a Shift-click; after the last file the
//! previous tool comes back.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// Private cursor metadata: the original queue entry for a placement request. The frontend
/// consumes it before opening import options; the engine removes it before direct placement.
pub const SOURCE_INDEX: &str = "__placeSourceIndex";

/// Whether a cursor placement was a click under the pointer tolerance, rather than a drag.
pub const CLICK: &str = "__placeCursorClick";

/// The detected format of the queued file for a cursor placement request.
pub const FORMAT: &str = "__placeCursorFormat";

/// One loaded file.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    /// Its position in the original load, retained when other entries are discarded.
    source_index: usize,
    /// `file.place` params (the file and its options).
    params: Value,
    name: String,
    /// The file's detected format, when supplied by the queue.
    format: Option<String>,
    /// Its size at 100% (pt).
    width: f64,
    height: f64,
}

#[derive(Default)]
pub struct PlaceTool {
    entries: Vec<Entry>,
    /// How many files the last load held, before any was placed or discarded.
    total: usize,
    current: usize,
    /// The tool to return to when the last file is placed or discarded.
    prev: Option<String>,
    /// Pressed at, and the current drag point.
    drag: Option<(Point, Point)>,
}

impl PlaceTool {
    fn entry(&self) -> Option<&Entry> {
        self.entries.get(self.current)
    }

    /// The box the current file goes into for a press at `a` released at `b`: its 100% size with
    /// its top-left corner at `a` for a click (under `tol`), else grown from `a` towards `b` with
    /// its aspect kept.
    fn target(&self, a: Point, b: Point, tol: f64) -> Option<Rect> {
        let e = self.entry()?;
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        if dx.abs().max(dy.abs()) < tol || e.width <= 0.0 || e.height <= 0.0 {
            return Some(Rect::new(a.x, a.y, a.x + e.width, a.y + e.height));
        }
        let k = (dx.abs() / e.width).max(dy.abs() / e.height);
        let (w, h) = (e.width * k, e.height * k);
        let x = if dx < 0.0 { a.x - w } else { a.x };
        let y = if dy < 0.0 { a.y - h } else { a.y };
        Some(Rect::new(x, y, x + w, y + h))
    }

    /// Drop the current file; after the last one, back to the previous tool.
    fn discard(&mut self) -> Vec<Action> {
        if self.current < self.entries.len() {
            self.entries.remove(self.current);
        }
        if self.entries.is_empty() {
            self.current = 0;
            self.total = 0;
            return vec![Action::SwitchTool(self.prev.clone().unwrap_or_else(|| "selection".into()))];
        }
        self.current %= self.entries.len();
        vec![]
    }

    fn cycle(&mut self, forward: bool) {
        let n = self.entries.len();
        if n > 0 {
            self.current = if forward { (self.current + 1) % n } else { (self.current + n - 1) % n };
        }
    }
}

impl Tool for PlaceTool {
    fn id(&self) -> &'static str {
        "place"
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down if self.entry().is_some() => self.drag = Some((ev.pos, ev.pos)),
            PointerKind::Drag => {
                if let Some((a, _)) = self.drag {
                    self.drag = Some((a, ev.pos));
                }
            }
            PointerKind::Up => {
                let Some((a, _)) = self.drag.take() else { return vec![] };
                let (Some(r), Some(e)) = (self.target(a, ev.pos, cx.tol(3.0)), self.entry()) else { return vec![] };
                let mut p = e.params.clone();
                p[SOURCE_INDEX] = json!(e.source_index);
                let clicked = (ev.pos.x - a.x).abs().max((ev.pos.y - a.y).abs()) < cx.tol(3.0);
                p[CLICK] = json!(clicked);
                if let Some(format) = &e.format {
                    p[FORMAT] = json!(format);
                }
                p["rect"] = json!([r.x0, r.y0, r.width(), r.height()]);
                // A Shift-click (not a drag) asks for the file's import options before placing it.
                if ev.mods.shift && clicked {
                    p["showImportOptions"] = json!(true);
                }
                let mut acts = vec![Action::Exec("file.place".into(), p)];
                acts.extend(self.discard());
                return acts;
            }
            _ => {}
        }
        vec![]
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        match key {
            ToolKey::Escape if self.drag.take().is_some() => vec![],
            ToolKey::Escape => self.discard(),
            ToolKey::Left | ToolKey::Up => {
                self.cycle(false);
                vec![]
            }
            ToolKey::Right | ToolKey::Down => {
                self.cycle(true);
                vec![]
            }
            _ => vec![],
        }
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        !self.entries.is_empty() && matches!(key, ToolKey::Escape | ToolKey::Left | ToolKey::Right | ToolKey::Up | ToolKey::Down)
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some((a, b)) = self.drag else { return vec![] };
        let Some(r) = self.target(a, b, cx.tol(3.0)) else { return vec![] };
        let mut o = vec![Overlay::Marquee(r)];
        if cx.measurement_labels {
            o.push(Overlay::Measure { p: b, text: cx.size_label(r.width(), r.height()) });
        }
        o
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }

    /// `{count, total, current, sourceIndex, name, width, height, names}`: what the cursor holds (no file data);
    /// `total` is how many files the load held.
    fn options(&self) -> Value {
        let e = self.entry();
        json!({
            "count": self.entries.len(),
            "total": self.total,
            "current": self.current,
            "sourceIndex": e.map(|e| e.source_index),
            "name": e.map(|e| &e.name),
            "width": e.map(|e| e.width),
            "height": e.map(|e| e.height),
            "names": self.entries.iter().map(|e| &e.name).collect::<Vec<_>>(),
        })
    }

    /// `queue`: `{entries: [{params, name, width, height, format?}], prev?}` loads the cursor (replacing what
    /// it held); `current`: index of the file to place next.
    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "queue" => {
                let entries: Vec<Entry> = value["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(source_index, e)| {
                        Some(Entry {
                            source_index,
                            params: e.get("params").filter(|p| p.is_object())?.clone(),
                            name: e["name"].as_str().unwrap_or_default().to_string(),
                            format: e["format"].as_str().map(str::to_string),
                            width: e["width"].as_f64().filter(|v| v.is_finite())?,
                            height: e["height"].as_f64().filter(|v| v.is_finite())?,
                        })
                    })
                    .collect();
                self.total = entries.len();
                self.entries = entries;
                self.current = 0;
                self.drag = None;
                if let Some(prev) = value["prev"].as_str() {
                    self.prev = Some(prev.to_string());
                }
            }
            "current" => {
                if let Some(i) = value.as_u64().map(|i| i as usize).filter(|i| *i < self.entries.len()) {
                    self.current = i;
                }
            }
            _ => {}
        }
    }

    /// A queue whose every entry has its `params` object and a finite `width` and `height`, and
    /// `current` within the queue held.
    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        match key {
            "queue" => check_queue(value).map(drop),
            "current" => check_current(value, self.entries.len()),
            _ => Err(crate::option_check::unknown(key)),
        }
    }

    /// As [`Self::check_option`], except that a `current` given with a `queue` is an index into
    /// that queue (the queue is set first).
    fn check_options(&self, values: &serde_json::Map<String, Value>) -> Result<(), String> {
        let mut held = self.entries.len();
        if let Some(queue) = values.get("queue") {
            held = check_queue(queue)?;
        }
        for (k, v) in values {
            match k.as_str() {
                "queue" => {}
                "current" => check_current(v, held)?,
                _ => self.check_option(k, v)?,
            }
        }
        Ok(())
    }

    /// Switching tools discards what the cursor holds.
    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.entries.clear();
        self.total = 0;
        self.drag = None;
        vec![]
    }
}

/// The number of files `queue` holds, or an error when an entry lacks its `params` object or a
/// finite `width` and `height`.
fn check_queue(queue: &Value) -> Result<usize, String> {
    let entry = |e: &Value| {
        e.get("params").is_some_and(Value::is_object)
            && e.get("name").is_none_or(Value::is_string)
            && ["width", "height"].iter().all(|k| e.get(k).and_then(Value::as_f64).is_some_and(f64::is_finite))
    };
    let entries = match queue.get("entries") {
        None => Some(0),
        Some(e) => e.as_array().filter(|a| a.iter().all(entry)).map(Vec::len),
    };
    match entries {
        Some(n) if queue.is_object() && queue.get("prev").is_none_or(Value::is_string) => Ok(n),
        _ => Err("`queue` must be {entries: [{params, name, width, height}], prev?}: each entry with a params object and a finite \
                  width and height"
            .into()),
    }
}

/// `current` is the index of one of the `held` files.
fn check_current(current: &Value, held: usize) -> Result<(), String> {
    match held {
        _ if current.as_u64().is_some_and(|i| i < held as u64) => Ok(()),
        0 => Err("`current` can't be set: no file is queued".into()),
        _ => Err(format!("`current` must be the index of a queued file, from 0 to {}", held - 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{cx, doc_with_rect, paint};

    fn loaded(n: usize) -> PlaceTool {
        let mut t = PlaceTool::default();
        let entries: Vec<Value> =
            (0..n).map(|i| json!({"params": {"path": format!("f{i}.png")}, "name": format!("f{i}.png"), "width": 40.0, "height": 20.0})).collect();
        t.set_option("queue", &json!({"entries": entries, "prev": "pen"}));
        t
    }

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    #[test]
    fn click_places_at_100_percent_and_drag_keeps_the_aspect() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = loaded(3);
        t.pointer(&c, &ev(PointerKind::Down, 10.0, 10.0));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 11.0, 10.0));
        assert_eq!(
            acts,
            vec![Action::Exec(
                "file.place".into(),
                json!({"path": "f0.png", "__placeSourceIndex": 0, "__placeCursorClick": true, "rect": [10.0, 10.0, 40.0, 20.0]})
            )]
        );
        // A drag up and to the left grows the box from the press point, aspect kept.
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0));
        t.pointer(&c, &ev(PointerKind::Drag, 20.0, 90.0));
        let c_marquee_only = ToolContext { measurement_labels: false, ..c };
        assert_eq!(t.overlays(&c_marquee_only), vec![Overlay::Marquee(Rect::new(20.0, 60.0, 100.0, 100.0))]);
        let acts = t.pointer(&c, &ev(PointerKind::Up, 20.0, 90.0));
        assert_eq!(
            acts[0],
            Action::Exec(
                "file.place".into(),
                json!({"path": "f1.png", "__placeSourceIndex": 1, "__placeCursorClick": false, "rect": [20.0, 60.0, 80.0, 40.0]})
            )
        );
        assert_eq!(t.options()["count"], 1);
        // Placing the last file returns to the previous tool.
        t.pointer(&c, &ev(PointerKind::Down, 0.0, 0.0));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 0.0, 0.0));
        assert_eq!(acts.last(), Some(&Action::SwitchTool("pen".into())));
        assert!(!t.claims_key(&c, ToolKey::Escape), "an empty cursor takes no keys");
    }

    /// Queue entries carry their optional detected format into click and drag requests.
    #[test]
    fn queued_format_is_carried_into_placement_params() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let c = cx(&d, &s, &p);
        for format in [None, Some("hpgl"), Some("png")] {
            let mut entry = json!({"params": {"name": "pages"}, "name": "pages", "width": 40.0, "height": 20.0});
            if let Some(format) = format {
                entry["format"] = json!(format);
            }
            for drag in [false, true] {
                let mut t = PlaceTool::default();
                t.set_option("queue", &json!({"entries": [entry]}));
                t.pointer(&c, &ev(PointerKind::Down, 10.0, 10.0));
                let x = if drag { 100.0 } else { 10.0 };
                let acts = t.pointer(&c, &ev(PointerKind::Up, x, 10.0));
                assert!(matches!(&acts[0], Action::Exec(cmd, params)
                    if cmd == "file.place" && params.get(FORMAT) == format.map(Value::from).as_ref()));
            }
        }
    }

    #[test]
    fn a_shift_click_asks_for_the_import_options_and_a_shift_drag_does_not() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let c = cx(&d, &s, &p);
        let shift = Mods { shift: true, ..Mods::default() };
        let mut t = loaded(3);
        t.pointer(&c, &ev(PointerKind::Down, 10.0, 10.0).with_mods(shift));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 11.0, 10.0).with_mods(shift));
        let asked = json!({"path": "f0.png", "__placeSourceIndex": 0, "__placeCursorClick": true, "rect": [10.0, 10.0, 40.0, 20.0], "showImportOptions": true});
        assert_eq!(acts, vec![Action::Exec("file.place".into(), asked)]);
        assert_eq!(t.options()["names"], json!(["f1.png", "f2.png"]), "the cursor goes on to the next file");
        // A Shift-drag places at the dragged size, as a drag does.
        t.pointer(&c, &ev(PointerKind::Down, 100.0, 100.0).with_mods(shift));
        t.pointer(&c, &ev(PointerKind::Drag, 20.0, 90.0).with_mods(shift));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 20.0, 90.0).with_mods(shift));
        assert_eq!(
            acts[0],
            Action::Exec(
                "file.place".into(),
                json!({"path": "f1.png", "__placeSourceIndex": 1, "__placeCursorClick": false, "rect": [20.0, 60.0, 80.0, 40.0]})
            )
        );
        // Shift released before the button: a plain click.
        t.pointer(&c, &ev(PointerKind::Down, 0.0, 0.0).with_mods(shift));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 0.0, 0.0));
        assert_eq!(
            acts[0],
            Action::Exec(
                "file.place".into(),
                json!({"path": "f2.png", "__placeSourceIndex": 2, "__placeCursorClick": true, "rect": [0.0, 0.0, 40.0, 20.0]})
            )
        );
        assert_eq!(acts.last(), Some(&Action::SwitchTool("pen".into())));
        // An empty cursor places nothing on a Shift-click.
        t.pointer(&c, &ev(PointerKind::Down, 0.0, 0.0).with_mods(shift));
        assert!(t.pointer(&c, &ev(PointerKind::Up, 0.0, 0.0).with_mods(shift)).is_empty());
    }

    #[test]
    fn measurement_labels_gate_the_place_size_readout() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let base = cx(&d, &s, &p);
        let mut t = loaded(1);
        t.pointer(&base, &ev(PointerKind::Down, 100.0, 100.0));
        t.pointer(&base, &ev(PointerKind::Drag, 20.0, 90.0));
        let r = Rect::new(20.0, 60.0, 100.0, 100.0);
        for on in [false, true] {
            let c = ToolContext { measurement_labels: on, ..base };
            let o = t.overlays(&c);
            assert!(o.iter().any(|x| matches!(x, Overlay::Marquee(_))));
            let measures = o.iter().filter(|x| matches!(x, Overlay::Measure { .. })).count();
            assert_eq!(measures, usize::from(on), "measurement labels {on}");
            if on {
                assert!(o.iter().any(
                    |x| matches!(x, Overlay::Measure { p, text, .. } if *p == Point::new(20.0, 90.0) && text == &c.size_label(r.width(), r.height()))
                ));
            }
        }
    }

    #[test]
    fn arrows_cycle_and_escape_discards() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = loaded(3);
        assert!(t.claims_key(&c, ToolKey::Left) && t.claims_key(&c, ToolKey::Escape));
        t.key(&c, ToolKey::Left, Mods::default());
        assert_eq!(t.options()["name"], "f2.png");
        t.key(&c, ToolKey::Down, Mods::default());
        assert_eq!(t.options()["name"], "f0.png");
        assert!(t.key(&c, ToolKey::Escape, Mods::default()).is_empty());
        assert_eq!(t.options()["names"], json!(["f1.png", "f2.png"]));
        t.key(&c, ToolKey::Escape, Mods::default());
        assert_eq!(t.key(&c, ToolKey::Escape, Mods::default()), vec![Action::SwitchTool("pen".into())]);
    }

    #[test]
    fn the_total_is_the_size_of_the_load_until_the_cursor_empties() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let c = cx(&d, &s, &p);
        let counts = |t: &PlaceTool| (t.options()["count"].clone(), t.options()["total"].clone());
        let mut t = loaded(3);
        assert_eq!(counts(&t), (json!(3), json!(3)));
        t.pointer(&c, &ev(PointerKind::Down, 0.0, 0.0));
        t.pointer(&c, &ev(PointerKind::Up, 0.0, 0.0));
        assert_eq!(counts(&t), (json!(2), json!(3)), "a placed file leaves the total");
        t.key(&c, ToolKey::Escape, Mods::default());
        assert_eq!(counts(&t), (json!(1), json!(3)), "a discarded file leaves the total");
        // A new load replaces the total, and an empty cursor has none.
        let mut t = loaded(3);
        t.set_option("queue", &json!({"entries": [{"params": {"path": "g.png"}, "name": "g.png", "width": 4.0, "height": 2.0}]}));
        assert_eq!(counts(&t), (json!(1), json!(1)));
        t.key(&c, ToolKey::Escape, Mods::default());
        assert_eq!(counts(&t), (json!(0), json!(0)));
        let mut t = loaded(2);
        t.deactivate(&c);
        assert_eq!(counts(&t), (json!(0), json!(0)));
    }

    #[test]
    fn source_indices_survive_removal_in_cursor_requests() {
        let (d, _) = doc_with_rect();
        let (s, p) = (Default::default(), paint());
        let c = cx(&d, &s, &p);
        let mut t = loaded(3);
        t.key(&c, ToolKey::Right, Mods::default());
        assert_eq!(t.options()["sourceIndex"], 1);
        t.key(&c, ToolKey::Escape, Mods::default());
        assert_eq!((t.options()["current"].clone(), t.options()["sourceIndex"].clone()), (json!(1), json!(2)));
        t.pointer(&c, &ev(PointerKind::Down, 0.0, 0.0));
        let acts = t.pointer(&c, &ev(PointerKind::Up, 0.0, 0.0));
        assert_eq!(
            acts,
            vec![Action::Exec(
                "file.place".into(),
                json!({"path": "f2.png", "__placeSourceIndex": 2, "__placeCursorClick": true, "rect": [0.0, 0.0, 40.0, 20.0]})
            )]
        );
        assert_eq!(t.options()["sourceIndex"], 0);
        assert!(t.check_option("sourceIndex", &json!(0)).is_err(), "the source identity is read only");
        t.key(&c, ToolKey::Escape, Mods::default());
        assert_eq!(t.options()["sourceIndex"], Value::Null);
    }
}
