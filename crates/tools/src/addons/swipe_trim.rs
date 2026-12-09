//! Trim Tool: drag across paths to remove the stretches the drag crosses, each up to the nearest
//! places where other paths, or the path itself, cross it (or out to an open end). A path nothing
//! crosses goes whole. On release it runs `addon.pathtools.trim` with the drag's track, as one undo
//! step: when the drag reaches selected paths only those are trimmed, a new loose end is welded to
//! an open end lying on it on the same layer, and what is left becomes the selection.
//!
//! Its options (Return or a double-click on its button): the trail's colour, whether only the
//! selected paths a drag reaches are trimmed, and whether new ends are welded, only on the same
//! layer and only between paths of the same style; whether a piece keeps its part of a width
//! profile, and whether joined paths keep both profiles one after the other.
//!
//! Hovering and clicking do nothing. While the button is down a dashed trail follows the pointer.
//! Alt draws a straight line from where Alt went down instead (Shift with it keeps it to 45°
//! steps), and only that line trims. Keys during a drag: N leaves this drag's ends apart, J welds
//! them, D fits a width profile whole to each piece and S gives each piece its part of it, C changes the trail's colour (kept for later drags), Escape drops the drag.

use craft_geom::Point;
use serde_json::{Value, json};

use crate::xform::polygon;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The tool's id.
pub const ID: &str = "trimTool";
/// The command the tool runs.
const COMMAND: &str = "addon.pathtools.trim";
/// A drag shorter than this many screen pixels trims nothing.
const MIN_DRAG_PX: f64 = 3.0;
/// The most points a track keeps (one per screen pixel dragged). A longer drag is dropped.
const MAX_POINTS: usize = super::trim::MAX_POINTS;
/// The trail's line width (screen pixels).
const TRAIL_PX: f32 = 2.0;
/// The trail colours C steps through, each with its option value, the first the default.
pub const COLOURS: [(&str, [u8; 3]); 6] = [
    ("blue", [0x3d, 0x8b, 0xff]),
    ("red", [0xff, 0x2a, 0x2a]),
    ("magenta", [0xff, 0x3d, 0xfc]),
    ("green", [0x1f, 0xc2, 0x4a]),
    ("cyan", [0x00, 0xc8, 0xe0]),
    ("black", [0x00, 0x00, 0x00]),
];
/// The dialog [`Action::Dialog`] opens for the tool's options.
pub const OPTIONS_DIALOG: &str = "trimToolOptions";
/// What the status bar (a live region, in the interface language) says while a keyboard line is
/// placed: its start, then its end.
pub const PLACE_START: &str = "Trim line: move its start with the arrow keys, then press Return";
pub const PLACE_END: &str = "Trim line: move its end with the arrow keys, then press Return to trim";
/// The tool's yes-or-no options, each with its default.
pub const SWITCHES: [(&str, bool); 6] =
    [("preferSelected", true), ("join", true), ("sameLayer", true), ("sameStyle", false), ("splitProfiles", true), ("weldProfiles", true)];

/// What this drag does with new loose ends, when a key overrides the usual rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JoinOverride {
    Never,
    Always,
}

/// A trim line placed with the keyboard: Shift+Return starts it where the pointer last was, the
/// arrow keys move its current point, Return fixes the start and then trims.
#[derive(Clone, Copy, Debug, PartialEq)]
struct KeyLine {
    start: Point,
    /// The end, once the start is fixed.
    end: Option<Point>,
}

pub struct TrimTool {
    /// The line being placed with the keyboard.
    keys: Option<KeyLine>,
    /// Where the pointer last was over the canvas: where a keyboard line starts.
    last: Point,
    /// The pointer's track since the press, while the button is down.
    track: Vec<Point>,
    /// Where Alt went down, while it is held: the drag is then the straight line from there.
    straight_from: Option<Point>,
    /// The pointer, Shift's 45° steps applied to a straight line.
    end: Point,
    /// The pointer went `MIN_DRAG_PX` or more from the press.
    moved: bool,
    join: Option<JoinOverride>,
    /// D (false) or S (true) during the drag: whether its pieces keep their part of a width profile.
    split: Option<bool>,
    /// Index into [`COLOURS`].
    colour: usize,
    prefer_selected: bool,
    auto_join: bool,
    same_layer: bool,
    same_style: bool,
    split_profiles: bool,
    weld_profiles: bool,
}

impl Default for TrimTool {
    fn default() -> Self {
        Self {
            keys: None,
            last: Point::ZERO,
            track: vec![],
            straight_from: None,
            end: Point::ZERO,
            moved: false,
            join: None,
            colour: 0,
            prefer_selected: SWITCHES[0].1,
            auto_join: SWITCHES[1].1,
            same_layer: SWITCHES[2].1,
            same_style: SWITCHES[3].1,
            split_profiles: SWITCHES[4].1,
            weld_profiles: SWITCHES[5].1,
            split: None,
        }
    }
}

impl TrimTool {
    fn reset(&mut self) {
        self.keys = None;
        self.track.clear();
        self.straight_from = None;
        self.moved = false;
        self.join = None;
        self.split = None;
    }

    fn active(&self) -> bool {
        !self.track.is_empty() || self.keys.is_some()
    }

    /// The point the arrow keys move and the label names.
    fn tip(&self) -> Point {
        match self.keys {
            Some(KeyLine { end: Some(e), .. }) => e,
            Some(k) => k.start,
            None => self.end,
        }
    }

    /// The line the drag trims along: the straight line while Alt is held, else the track to the
    /// pointer.
    fn line(&self) -> Vec<Point> {
        if let Some(k) = self.keys {
            return k.end.map_or_else(Vec::new, |e| vec![k.start, e]);
        }
        if let Some(a) = self.straight_from {
            return vec![a, self.end];
        }
        let mut pts = self.track.clone();
        if pts.last().is_some_and(|p| *p != self.end) {
            pts.push(self.end);
        }
        pts
    }

    /// The parameters of the trim for `line`.
    fn params(&self, line: &[Point]) -> serde_json::Value {
        let points: Vec<_> = line.iter().map(|p| json!([p.x, p.y])).collect();
        let join = match self.join {
            Some(JoinOverride::Never) => false,
            Some(JoinOverride::Always) => true,
            None => self.auto_join,
        };
        let join = if join { json!({"sameLayer": self.same_layer, "sameStyle": self.same_style}) } else { json!(false) };
        json!({
            "points": points,
            "preferSelected": self.prefer_selected,
            "joinEnds": join,
            "selectResult": true,
            "splitProfiles": self.split.unwrap_or(self.split_profiles),
            "weldProfiles": self.weld_profiles,
        })
    }

    /// Follow the pointer to `ev`: Alt going down starts a straight line there, Alt let go goes
    /// back to the track.
    fn follow(&mut self, cx: &ToolContext, ev: &PointerEvent) {
        self.moved |= self.track.first().is_some_and(|s| s.distance(ev.pos) >= cx.tol(MIN_DRAG_PX));
        match (ev.mods.alt, self.straight_from) {
            (true, None) => self.straight_from = Some(ev.pos),
            (false, Some(_)) => self.straight_from = None,
            _ => {}
        }
        self.end = match self.straight_from {
            Some(a) if ev.mods.shift => a + craft_geom::constrain_angle_from(ev.pos - a, 45.0, cx.constrain_angle),
            _ => ev.pos,
        };
    }

    fn switch_mut(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            "preferSelected" => &mut self.prefer_selected,
            "join" => &mut self.auto_join,
            "sameLayer" => &mut self.same_layer,
            "sameStyle" => &mut self.same_style,
            "splitProfiles" => &mut self.split_profiles,
            "weldProfiles" => &mut self.weld_profiles,
            _ => return None,
        })
    }

    /// The overrides of this drag, as the label beside the pointer names them.
    fn label(&self) -> Option<String> {
        let join = self.join.map(|j| match j {
            JoinOverride::Never => "No join",
            JoinOverride::Always => "Join",
        });
        let split = self.split.map(|s| if s { "Split widths" } else { "Fit widths" });
        let place = self.keys.map(|k| if k.end.is_some() { "End: Return trims" } else { "Start: Return sets it" });
        let words: Vec<&str> = [place, join, split].into_iter().flatten().collect();
        (!words.is_empty()).then(|| words.join(" · "))
    }
}

impl Tool for TrimTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.active()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        // A press or a lost release drops a keyboard line: its instruction leaves the status bar.
        let dropped = || if self.keys.is_some() { vec![Action::Status(String::new())] } else { vec![] };
        if !ev.pos.is_finite() {
            if ev.kind == PointerKind::Up {
                let out = dropped();
                self.reset();
                return out;
            }
            return vec![];
        }
        if matches!(ev.kind, PointerKind::Move | PointerKind::Drag | PointerKind::Down) {
            self.last = ev.pos;
        }
        match ev.kind {
            PointerKind::Down => {
                let out = dropped();
                self.reset();
                self.track.push(ev.pos);
                self.end = ev.pos;
                self.straight_from = ev.mods.alt.then_some(ev.pos);
                out
            }
            PointerKind::Drag if self.active() => {
                self.follow(cx, ev);
                if self.track.last().is_none_or(|p| p.distance(ev.pos) >= cx.tol(1.0)) {
                    // A track cut short would cross other stretches than the one drawn: drop it.
                    if self.track.len() >= MAX_POINTS {
                        self.reset();
                        return vec![];
                    }
                    self.track.push(ev.pos);
                }
                vec![]
            }
            PointerKind::Up => {
                // Only a drag ends here: a release left over from a track Escape canceled leaves a
                // keyboard line, and its instruction, as they are.
                if self.track.is_empty() {
                    return vec![];
                }
                self.follow(cx, ev);
                let line = self.line();
                let moved = self.moved;
                let params = self.params(&line);
                self.reset();
                if !moved || line.len() < 2 { vec![] } else { vec![Action::Exec(COMMAND.into(), params)] }
            }
            _ => vec![],
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        if let Some(k) = self.keys.as_mut() {
            if let Some(d) = cx.arrow_nudge(key, mods) {
                match k.end.as_mut() {
                    Some(e) => *e += d,
                    None => k.start += d,
                }
                return vec![];
            }
            if key == ToolKey::Enter {
                let Some(end) = k.end else {
                    k.end = Some(k.start);
                    return vec![Action::Status(PLACE_END.into())];
                };
                let line = [k.start, end];
                let params = self.params(&line);
                self.reset();
                let mut out = vec![Action::Status(String::new())];
                if line[0] != line[1] {
                    out.push(Action::Exec(COMMAND.into(), params));
                }
                return out;
            }
            if key == ToolKey::Escape {
                self.reset();
                return vec![Action::Status(String::new())];
            }
        }
        match key {
            ToolKey::Enter if !self.active() && mods.shift => {
                self.keys = Some(KeyLine { start: self.last, end: None });
                return vec![Action::Status(PLACE_START.into())];
            }
            ToolKey::Enter if !self.active() => return vec![Action::Dialog(OPTIONS_DIALOG.into(), json!({}))],
            ToolKey::Escape => self.reset(),
            ToolKey::Letter('n') if self.active() => self.join = Some(JoinOverride::Never),
            ToolKey::Letter('j') if self.active() => self.join = Some(JoinOverride::Always),
            ToolKey::Letter('d') if self.active() => self.split = Some(false),
            ToolKey::Letter('s') if self.active() => self.split = Some(true),
            ToolKey::Letter('c') if self.active() => self.colour = (self.colour + 1) % COLOURS.len(),
            _ => {}
        }
        vec![]
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        match key {
            ToolKey::Enter => !self.active() || self.keys.is_some(),
            ToolKey::Up | ToolKey::Down | ToolKey::Left | ToolKey::Right => self.keys.is_some(),
            _ => self.active() && matches!(key, ToolKey::Escape | ToolKey::Letter('n' | 'j' | 'c' | 'd' | 's')),
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if !self.active() {
            return vec![];
        }
        let mut out = vec![];
        let line = self.line();
        if line.len() >= 2 {
            out.push(Overlay::Path { path: polygon(&line, false), color: COLOURS[self.colour].1, width: TRAIL_PX, dashed: true });
        }
        if let Some(k) = self.keys {
            for p in [Some(k.start), k.end].into_iter().flatten() {
                out.push(Overlay::Anchor { p, color: COLOURS[self.colour].1, filled: p == self.tip(), size: 7.0 });
            }
        }
        if let Some(text) = self.label() {
            out.push(Overlay::Measure { p: self.tip() + craft_geom::Vec2::new(cx.tol(14.0), 0.0), text });
        }
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Knife
    }

    fn options(&self) -> Value {
        let mut o = json!({ "color": COLOURS[self.colour].0 });
        for (key, value) in [
            ("preferSelected", self.prefer_selected),
            ("join", self.auto_join),
            ("sameLayer", self.same_layer),
            ("sameStyle", self.same_style),
            ("splitProfiles", self.split_profiles),
            ("weldProfiles", self.weld_profiles),
        ] {
            o[key] = json!(value);
        }
        o
    }

    fn set_option(&mut self, key: &str, v: &Value) {
        if key == "color" {
            if let Some(i) = COLOURS.iter().position(|(id, _)| Some(*id) == v.as_str()) {
                self.colour = i;
            }
        } else if let (Some(slot), Some(on)) = (self.switch_mut(key), v.as_bool()) {
            *slot = on;
        }
    }

    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        if key == "color" {
            let ids: Vec<&str> = COLOURS.iter().map(|(id, _)| *id).collect();
            return crate::option_check::one_of(key, v, &ids);
        }
        if SWITCHES.iter().any(|(k, _)| *k == key) {
            return crate::option_check::boolean(key, v);
        }
        Err(crate::option_check::unknown(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent::new(kind, x, y)
    }

    fn alt(mut e: PointerEvent, shift: bool) -> PointerEvent {
        e.mods.alt = true;
        e.mods.shift = shift;
        e
    }

    fn points(a: &[Action]) -> Vec<(f64, f64)> {
        let [Action::Exec(c, p)] = a else { panic!("one command: {a:?}") };
        assert_eq!(c, COMMAND);
        p["points"].as_array().unwrap().iter().map(|q| (q[0].as_f64().unwrap(), q[1].as_f64().unwrap())).collect()
    }

    #[test]
    fn a_click_does_nothing_and_a_drag_trims_along_its_track_and_joins() {
        let (d, _) = doc_with_rect();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let mut t = TrimTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 10.0, 10.0));
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 10.5, 10.0)).is_empty(), "a click trims nothing");
        t.pointer(&cx, &ev(PointerKind::Down, 10.0, 10.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 40.0, 30.0));
        assert!(matches!(t.overlays(&cx).as_slice(), [Overlay::Path { dashed: true, .. }]), "a dashed trail");
        let up = t.pointer(&cx, &ev(PointerKind::Up, 80.0, 30.0));
        assert_eq!(points(&up), vec![(10.0, 10.0), (40.0, 30.0), (80.0, 30.0)]);
        let Action::Exec(_, p) = &up[0] else { panic!("a command") };
        assert!(p["joinEnds"].is_object() && p["preferSelected"] == true && p["selectResult"] == true);
        assert!(!t.busy());
    }

    #[test]
    fn alt_trims_only_along_a_straight_line_from_where_it_went_down() {
        let (d, _) = doc_with_rect();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let mut t = TrimTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 20.0, 50.0));
        t.pointer(&cx, &alt(ev(PointerKind::Drag, 30.0, 50.0), false));
        t.pointer(&cx, &alt(ev(PointerKind::Drag, 90.0, 0.0), false));
        let line = points(&t.pointer(&cx, &alt(ev(PointerKind::Up, 130.0, 52.0), true)));
        assert!(matches!(line.as_slice(), [(30.0, 50.0), (x, y)] if *x > 100.0 && (*y - 50.0).abs() < 1e-9), "Shift keeps it level: {line:?}");
    }

    #[test]
    fn its_options_shape_the_trim_and_c_changes_the_kept_colour() {
        let (d, _) = doc_with_rect();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let mut t = TrimTool::default();
        assert!(t.check_option("color", &json!("purple")).is_err() && t.check_option("join", &json!(1)).is_err());
        t.set_option("join", &json!(false));
        t.set_option("preferSelected", &json!(false));
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0));
        t.key(&cx, ToolKey::Letter('c'), Mods::default());
        let up = t.pointer(&cx, &ev(PointerKind::Up, 90.0, 50.0));
        let Action::Exec(_, p) = &up[0] else { panic!("a command") };
        assert_eq!((p["joinEnds"].clone(), p["preferSelected"].clone()), (json!(false), json!(false)));
        assert_ne!(t.options()["color"], json!(COLOURS[0].0), "C's colour stays an option after the drag");
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0));
        t.key(&cx, ToolKey::Letter('j'), Mods::default());
        let up = t.pointer(&cx, &ev(PointerKind::Up, 90.0, 50.0));
        let Action::Exec(_, p) = &up[0] else { panic!("a command") };
        assert!(p["joinEnds"].is_object(), "J joins with joining off");
        assert_eq!(p["splitProfiles"], true, "pieces keep their part of a profile to start");
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0));
        t.key(&cx, ToolKey::Letter('d'), Mods::default());
        let up = t.pointer(&cx, &ev(PointerKind::Up, 90.0, 50.0));
        let Action::Exec(_, p) = &up[0] else { panic!("a command") };
        assert_eq!(p["splitProfiles"], false, "D fits the whole profile for this drag");
        assert_eq!(t.key(&cx, ToolKey::Enter, Mods::default()), vec![Action::Dialog(OPTIONS_DIALOG.into(), json!({}))]);
    }

    #[test]
    fn n_leaves_the_ends_apart_and_escape_drops_the_drag() {
        let (d, _) = doc_with_rect();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let mut t = TrimTool::default();
        assert!(!t.claims_key(&cx, ToolKey::Letter('n')), "outside a drag N is the shortcuts'");
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 50.0));
        assert!(t.claims_key(&cx, ToolKey::Letter('n')));
        t.key(&cx, ToolKey::Letter('n'), Mods::default());
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { .. })), "a label names the override");
        let up = t.pointer(&cx, &ev(PointerKind::Up, 90.0, 50.0));
        let Action::Exec(_, p) = &up[0] else { panic!() };
        assert_eq!(p["joinEnds"], false);
        t.pointer(&cx, &ev(PointerKind::Down, 0.0, 0.0));
        t.pointer(&cx, &ev(PointerKind::Drag, 50.0, 50.0));
        t.key(&cx, ToolKey::Escape, Mods::default());
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 90.0, 50.0)).is_empty());
    }

    #[test]
    fn the_keyboard_places_a_line_and_return_trims_along_it() {
        let (d, _) = doc_with_rect();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&d, &sel, &p);
        let mut t = TrimTool::default();
        let shift = Mods { shift: true, ..Mods::default() };
        t.pointer(&cx, &ev(PointerKind::Move, 10.0, 20.0));
        assert!(!t.claims_key(&cx, ToolKey::Right), "outside a line the arrows nudge as always");
        assert_eq!(t.key(&cx, ToolKey::Enter, shift), vec![Action::Status(PLACE_START.into())], "Shift+Return starts a line and says so");
        assert!(t.claims_key(&cx, ToolKey::Right) && t.busy());
        t.key(&cx, ToolKey::Right, shift);
        assert_eq!(t.key(&cx, ToolKey::Enter, Mods::default()), vec![Action::Status(PLACE_END.into())], "the first Return fixes the start");
        t.key(&cx, ToolKey::Down, shift);
        t.key(&cx, ToolKey::Down, shift);
        assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { dashed: true, .. })), "the line shows");
        let done = t.key(&cx, ToolKey::Enter, Mods::default());
        assert_eq!(done.first(), Some(&Action::Status(String::new())), "the status clears");
        let line = points(&done[1..]);
        assert!(
            matches!(line.as_slice(), [(x0, y0), (x1, y1)] if *x0 > 10.0 && (y0 - 20.0).abs() < 1e-9 && x1 == x0 && y1 > y0),
            "from right of where the pointer was, straight down: {line:?}"
        );
        assert!(!t.busy());
        t.key(&cx, ToolKey::Enter, shift);
        assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Status(String::new())]);
        assert!(!t.busy(), "Escape drops a keyboard line");
        t.key(&cx, ToolKey::Enter, shift);
        assert!(t.pointer(&cx, &ev(PointerKind::Up, 5.0, 5.0)).is_empty() && t.busy(), "a stray release keeps the line");
        assert_eq!(t.key(&cx, ToolKey::Enter, Mods::default()), vec![Action::Status(PLACE_END.into())], "and its placement goes on");
        assert_eq!(t.pointer(&cx, &ev(PointerKind::Down, 5.0, 5.0)), vec![Action::Status(String::new())], "a press drops it and its status");
        assert!(t.pointer(&cx, &ev(PointerKind::Down, 5.0, 5.0)).is_empty(), "a press with no keyboard line leaves the status");
    }
}
