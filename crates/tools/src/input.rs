use super::{Deserialize, DrawingSelection, Point, Serialize, Value};
use vectorcraft_doc::NodeId;

/// Modifier keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mods {
    #[serde(default)]
    pub shift: bool,
    /// Option on macOS.
    #[serde(default)]
    pub alt: bool,
    /// Command on macOS, Ctrl elsewhere.
    #[serde(default)]
    pub cmd: bool,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub space: bool,
}

impl Mods {
    /// Reads `mods` from a JSON request, returning `None` when absent or null. Takes boolean
    /// `shift`, `alt`, `cmd` and `ctrl`, plus `space` if enabled, and rejects other fields.
    pub fn from_json(request: &Value, space: bool) -> Result<Option<Self>, String> {
        let malformed = || "`mods` must be an object of true or false values".to_owned();
        let Some(given) = request.get("mods").filter(|m| !m.is_null()) else { return Ok(None) };
        let given = given.as_object().ok_or_else(malformed)?;
        let takes: &[&str] = if space { &["shift", "alt", "cmd", "ctrl", "space"] } else { &["shift", "alt", "cmd", "ctrl"] };
        if let Some(other) = given.keys().find(|name| !takes.contains(&name.as_str())) {
            return Err(format!("`mods` takes only {}, not `{other}`", takes.join(", ")));
        }
        if given.values().any(|held| !held.is_boolean()) {
            return Err(malformed());
        }
        let held = |name: &str| given.get(name) == Some(&Value::Bool(true));
        Ok(Some(Self { shift: held("shift"), alt: held("alt"), cmd: held("cmd"), ctrl: held("ctrl"), space: held("space") }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PointerKind {
    /// Button pressed.
    Down,
    /// Moved with the button held.
    Drag,
    /// Button released.
    Up,
    /// Moved with no button (hover).
    Move,
    DoubleClick,
    /// The third click of a triple-click, after its press and release (the second click's
    /// release sends [`PointerKind::DoubleClick`]).
    TripleClick,
}

/// The names the `kind` of a JSON pointer event takes, as an error lists them.
const JSON_KINDS: &str = "down, drag, up, move, leave, doubleclick, tripleclick";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointerEvent {
    pub kind: PointerKind,
    /// Document coordinates.
    pub pos: Point,
    #[serde(default)]
    pub mods: Mods,
    /// Whether backquote is held for this event.
    #[serde(default)]
    pub backquote: bool,
    #[serde(default = "one")]
    pub pressure: f32,
    /// The pen's tilt, barrel rotation and finger wheel, when the pointer is a pen that reads any of
    /// them (a mouse: `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen: Option<PenPose>,
}

fn one() -> f32 {
    1.0
}

/// Whether the Cmd/Ctrl held during a selection tool's drag was already down at the press: in the
/// press itself, or as the press that lent the tool for one gesture (`lentByCmd`), whose Cmd/Ctrl
/// the session takes off the press while the drags after it still carry it. Only a Cmd/Ctrl pressed
/// after the press suspends snapping; once the press's Cmd/Ctrl is let go, pressing it again does.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PressCmd {
    /// The session lent the tool for this gesture by Cmd/Ctrl, which is still held.
    pub(crate) lent: bool,
    /// Cmd/Ctrl has been held since the press.
    held: bool,
}

impl PressCmd {
    /// Follow `ev`: a press notes whether Cmd/Ctrl is down for it, and any other event without
    /// Cmd/Ctrl forgets it.
    pub(crate) fn note(&mut self, ev: &PointerEvent) {
        if ev.kind == PointerKind::Down {
            self.held = ev.mods.cmd || self.lent;
        } else if !ev.mods.cmd {
            self.release();
        }
    }

    pub(crate) fn release(&mut self) {
        self.lent = false;
        self.held = false;
    }

    /// Whether a drag with `mods` goes without snapping: Cmd/Ctrl is down, pressed after the press.
    pub(crate) fn suspends_snapping(&self, mods: Mods) -> bool {
        mods.cmd && !self.held
    }
}

/// How a pen is held, as far as it reads it. Tilt is in degrees, each −90..90 as Pointer Events
/// give it, in document axes: `[x, y]`, x positive when the pen leans to the right and y positive
/// when it leans down the page. Rotation is the barrel's, in degrees clockwise (0..360). The wheel
/// is where an airbrush pen's finger wheel is set, 0..1 from one end of its travel to the other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PenPose {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tilt: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel: Option<f32>,
}

impl PenPose {
    /// Within its ranges: each tilt is clamped to −90..90, the rotation brought into 0..360 and the
    /// wheel clamped to 0..1; a tilt, rotation or wheel that is not a number is left out.
    pub fn sanitized(self) -> Self {
        let tilt = self.tilt.filter(|t| t.iter().all(|v| v.is_finite())).map(|t| t.map(|v| v.clamp(-90.0, 90.0)));
        // `rem_euclid` can round a tiny negative angle up to 360 itself.
        let rotation = self.rotation.filter(|r| r.is_finite()).map(|r| r.rem_euclid(360.0)).map(|r| if r >= 360.0 { 0.0 } else { r });
        let wheel = self.wheel.filter(|w| w.is_finite()).map(|w| w.clamp(0.0, 1.0));
        Self { tilt, rotation, wheel }
    }
}

impl PointerEvent {
    pub fn new(kind: PointerKind, x: f64, y: f64) -> Self {
        Self { kind, pos: Point::new(x, y), mods: Mods::default(), backquote: false, pressure: 1.0, pen: None }
    }
    pub fn with_mods(mut self, m: Mods) -> Self {
        self.mods = m;
        self
    }
    /// The pen `pressure` of a pointer event given as JSON (control channel, MCP): 0..1, default 1.
    pub fn json_pressure(e: &Value) -> f32 {
        e.get("pressure").and_then(Value::as_f64).filter(|f| f.is_finite()).map_or(1.0, |f| f.clamp(0.0, 1.0) as f32)
    }
    /// The pen's tilt and rotation of a pointer event given as JSON (control channel, MCP):
    /// `tiltX` and `tiltY` (degrees, −90..90, in document axes; one without the other is 0) and
    /// `rotation` (degrees clockwise, brought into 0..360) and `wheel` (an airbrush pen's finger
    /// wheel, clamped to 0..1). Values that are not numbers are left out; `None` without any.
    pub fn json_pen(e: &Value) -> Option<PenPose> {
        let num = |k: &str| e.get(k).and_then(Value::as_f64).filter(|f| f.is_finite());
        let tilt = |v: Option<f64>| v.map_or(0.0, |v| v.clamp(-90.0, 90.0) as f32);
        let (tx, ty) = (num("tiltX"), num("tiltY"));
        let tilt = (tx.is_some() || ty.is_some()).then(|| [tilt(tx), tilt(ty)]);
        let rotation = num("rotation").map(|r| r.rem_euclid(360.0) as f32);
        let pose = PenPose { tilt, rotation, wheel: num("wheel").map(|w| w.clamp(0.0, 1.0) as f32) }.sanitized();
        (pose != PenPose::default()).then_some(pose)
    }
    /// How long the pointer then holds still, in seconds, from a JSON pointer event's `holdMs`
    /// (0..60000; default 0): the time [`Tool::tick`] gets.
    pub fn json_hold(e: &Value) -> f64 {
        e.get("holdMs").and_then(Value::as_f64).filter(|f| f.is_finite()).map_or(0.0, |ms| ms.clamp(0.0, 60_000.0) / 1000.0)
    }
    /// Whether backquote is held, from the `backquote` of a JSON pointer event or request (control
    /// channel, MCP): `default` when the key is absent, an error when it is not a boolean.
    pub fn json_backquote(v: &Value, default: bool) -> Result<bool, String> {
        v.get("backquote").map_or(Ok(default), |b| b.as_bool().ok_or_else(|| "`backquote` must be a boolean".to_owned()))
    }
    /// The `mods` of a JSON pointer event, or of the packet that holds it (control channel, MCP):
    /// `None` when absent or null, and an error when it is not an object of booleans or names a key
    /// other than `shift`, `alt`, `cmd`, `ctrl` and `space`.
    pub fn json_mods(v: &Value) -> Result<Option<Mods>, String> {
        Mods::from_json(v, true)
    }
    /// The `x` and `y` of a JSON pointer event (control channel, MCP), in the event's own space: an
    /// error when either is absent, null or not a number.
    pub fn json_position(e: &Value) -> Result<Point, String> {
        let at = |k: &str| e.get(k).and_then(Value::as_f64).ok_or_else(|| format!("pointer event needs numeric `{k}`"));
        Ok(Point::new(at("x")?, at("y")?))
    }
    /// Reads and checks the `kind`, the position and the optional keys ([`Self::json_check`]) of a JSON pointer event
    /// (control channel, MCP). Returns `None` for `leave`, where coordinates are optional, null
    /// counts as omitted, and supplied coordinates must be numbers.
    pub fn json_step(e: &Value) -> Result<Option<(PointerKind, Point)>, String> {
        let kind = match e.get("kind").and_then(Value::as_str).unwrap_or("") {
            "down" => Some(PointerKind::Down),
            "drag" => Some(PointerKind::Drag),
            "up" => Some(PointerKind::Up),
            "move" => Some(PointerKind::Move),
            "doubleclick" | "dblclick" => Some(PointerKind::DoubleClick),
            "tripleclick" => Some(PointerKind::TripleClick),
            "leave" => None,
            other => return Err(format!("unknown pointer kind `{other}` ({JSON_KINDS})")),
        };
        Self::json_check(e)?;
        if let Some(kind) = kind {
            return Ok(Some((kind, Self::json_position(e)?)));
        }
        match ["x", "y"].into_iter().find(|k| e.get(k).is_some_and(|v| !v.is_null() && !v.is_number())) {
            Some(k) => Err(format!("`{k}` must be a number")),
            None => Ok(None),
        }
    }
    /// Checks the optional keys of a JSON pointer event (control channel, MCP): `pressure`,
    /// `holdMs`, `tiltX`, `tiltY`, `rotation` and `wheel` must be numbers, and `space` must be
    /// `doc` or `screen`. A key that is absent or null keeps its default.
    pub fn json_check(e: &Value) -> Result<(), String> {
        let given = |k: &str| e.get(k).filter(|v| !v.is_null());
        if let Some(k) =
            ["pressure", "holdMs", "tiltX", "tiltY", "rotation", "wheel"].into_iter().find(|k| given(k).is_some_and(|v| v.as_f64().is_none()))
        {
            return Err(format!("`{k}` must be a number"));
        }
        if given("space").is_some_and(|v| !matches!(v.as_str(), Some("doc" | "screen"))) {
            return Err("`space` must be doc or screen".to_owned());
        }
        Ok(())
    }
}

/// Keys tools care about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolKey {
    Enter,
    Escape,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    /// Illustrator: ↑/↓ while drawing a polygon/star change sides/points; `[`/`]` change sizes.
    BracketLeft,
    BracketRight,
    Tab,
    Home,
    End,
    /// A digit key 0–9 (5 while dragging with the Perspective Selection tool moves perpendicular
    /// to the plane).
    Digit(u8),
    /// A letter key a–z, lowercase (E while dragging a Selection or Group Selection marquee makes it
    /// select only the objects entirely inside it, and E again switches it back).
    Letter(char),
    /// Alt (Option on macOS) pressed and let go with no other key, click or wheel turn in between
    /// (the Quick Pen tool switches to its next action).
    AltTap,
}

/// What a tool asks the engine to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Start an interaction (snapshot the document). The label becomes the undo name.
    Begin(String),
    /// Replace the current preview with this command, applied to the snapshot.
    Preview(String, Value),
    /// Finish the interaction: keep the last preview as one undo step.
    Commit,
    /// Finish the tool's interaction and select one mesh and its points when it is still open.
    CommitMeshClick { id: NodeId, points: Vec<usize> },
    /// Abort the interaction: restore the snapshot.
    Cancel,
    /// Execute a command immediately (its own undo step, if it edits).
    Exec(String, Value),
    /// Ask the UI to open a dialog (e.g. click with the Rectangle tool → size dialog).
    Dialog(String, Value),
    /// Ask the UI to show and select a panel (e.g. a double-click on a corner widget with a shape
    /// tool → Transform).
    Panel(String),
    /// Switch to another tool (e.g. after placing a text frame).
    SwitchTool(String),
    /// Call the tool's `notify` after the preceding actions ran (e.g. to pick up a created object).
    Notify(String),
    /// Show this English message in the status bar (e.g. why a Shape Builder gesture built
    /// nothing); an empty message clears the status bar. It changes nothing in the document and
    /// records no undo step.
    Status(String),
    /// Restore a saved selection against the current document. Drop missing or uneditable
    /// objects and picks on paths whose subpaths changed. Records no undo step.
    Reselect(Box<DrawingSelection>),
    /// Clear the status bar when it still shows this English message, which a [`Action::Status`]
    /// put there; any other message stays.
    ClearStatus(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backquote_json_defaults_false_and_decodes_true() {
        let event = PointerEvent::new(PointerKind::Down, 10.0, 20.0);
        let mut value = serde_json::to_value(event).unwrap();
        value.as_object_mut().unwrap().remove("backquote");
        assert!(!serde_json::from_value::<PointerEvent>(value.clone()).unwrap().backquote);
        value["backquote"] = serde_json::json!(true);
        assert!(serde_json::from_value::<PointerEvent>(value).unwrap().backquote);
    }

    #[test]
    fn json_backquote_takes_the_default_only_when_absent() {
        use serde_json::json;
        assert_eq!(PointerEvent::json_backquote(&json!({}), true), Ok(true));
        assert_eq!(PointerEvent::json_backquote(&json!({"backquote": false}), true), Ok(false));
        assert_eq!(PointerEvent::json_backquote(&json!({"backquote": true}), false), Ok(true));
        for bad in [json!("true"), json!(1), json!(null)] {
            assert!(PointerEvent::json_backquote(&json!({"backquote": bad}), false).is_err(), "{bad}");
        }
    }

    #[test]
    fn json_mods_refuses_unknown_names_and_values_that_are_not_booleans() {
        use serde_json::json;
        let all = Mods { shift: true, alt: true, cmd: true, ctrl: true, space: true };
        for (given, mods) in [
            (json!({}), None),
            (json!({"mods": null}), None),
            (json!({"mods": {}}), Some(Mods::default())),
            (json!({"mods": {"alt": false, "space": true}}), Some(Mods { space: true, ..Mods::default() })),
            (json!({"mods": {"shift": true, "alt": true, "cmd": true, "ctrl": true, "space": true}}), Some(all)),
        ] {
            assert_eq!(PointerEvent::json_mods(&given), Ok(mods), "{given}");
        }
        for (name, held) in [("shfit", true), ("Shift", true), ("command", false)] {
            let refused = Err(format!("`mods` takes only shift, alt, cmd, ctrl, space, not `{name}`"));
            assert_eq!(PointerEvent::json_mods(&json!({"mods": {name: held}})), refused, "{name}");
        }
        for bad in [json!(true), json!([true]), json!({"shift": "yes"}), json!({"shift": null})] {
            let refused = Err("`mods` must be an object of true or false values".to_owned());
            assert_eq!(PointerEvent::json_mods(&json!({"mods": bad})), refused, "{bad}");
        }
    }

    #[test]
    fn json_position_needs_both_coordinates() {
        use serde_json::json;
        assert_eq!(PointerEvent::json_position(&json!({"x": 12, "y": -3.5})), Ok(Point::new(12.0, -3.5)));
        for (bad, key) in [(json!({"y": 5}), "x"), (json!({"x": 5}), "y"), (json!({"x": null, "y": 5}), "x"), (json!({"x": 5, "y": "5"}), "y")] {
            assert_eq!(PointerEvent::json_position(&bad), Err(format!("pointer event needs numeric `{key}`")), "{bad}");
        }
    }

    #[test]
    fn json_step_reads_a_leave_without_a_position() {
        use serde_json::json;
        assert_eq!(PointerEvent::json_step(&json!({"kind": "move", "x": 1, "y": 2})), Ok(Some((PointerKind::Move, Point::new(1.0, 2.0)))));
        for leave in [json!({"kind": "leave"}), json!({"kind": "leave", "x": null}), json!({"kind": "leave", "x": 1, "y": 2})] {
            assert_eq!(PointerEvent::json_step(&leave), Ok(None), "{leave}");
        }
        for (bad, error) in [
            (json!({"kind": "leave", "y": "2"}), "`y` must be a number".to_owned()),
            (json!({"kind": "leave", "space": "window"}), "`space` must be doc or screen".to_owned()),
            (json!({"kind": "move", "y": 2}), "pointer event needs numeric `x`".to_owned()),
            (json!({"kind": "wiggle"}), format!("unknown pointer kind `wiggle` ({JSON_KINDS})")),
            (json!({"x": 1, "y": 2}), format!("unknown pointer kind `` ({JSON_KINDS})")),
        ] {
            assert_eq!(PointerEvent::json_step(&bad), Err(error), "{bad}");
        }
    }

    #[test]
    fn json_check_refuses_pen_values_and_spaces_of_the_wrong_type() {
        use serde_json::json;
        for ok in [
            json!({}),
            json!({"pressure": 0.5, "holdMs": 10, "tiltX": -5, "tiltY": 5, "rotation": 400, "wheel": 0.25, "space": "screen"}),
            json!({"pressure": null, "space": null}),
            json!({"space": "doc"}),
        ] {
            assert_eq!(PointerEvent::json_check(&ok), Ok(()), "{ok}");
        }
        for k in ["pressure", "holdMs", "tiltX", "tiltY", "rotation", "wheel"] {
            for bad in [json!("1"), json!(true), json!([1])] {
                assert_eq!(PointerEvent::json_check(&json!({k: bad})), Err(format!("`{k}` must be a number")), "{k}: {bad}");
            }
        }
        for bad in [json!("screeen"), json!(true), json!(1)] {
            assert_eq!(PointerEvent::json_check(&json!({"space": bad})), Err("`space` must be doc or screen".to_owned()), "{bad}");
        }
    }

    #[test]
    fn json_pen_reads_the_wheel_within_its_range() {
        use serde_json::json;
        let wheel = |v: Value| PointerEvent::json_pen(&json!({"wheel": v})).and_then(|q| q.wheel);
        assert_eq!(wheel(json!(0.25)), Some(0.25));
        assert_eq!(wheel(json!(-3)), Some(0.0));
        assert_eq!(wheel(json!(7)), Some(1.0));
        assert_eq!(wheel(json!(null)), None);
        assert_eq!(PointerEvent::json_pen(&json!({"wheel": 0.5})), Some(PenPose { wheel: Some(0.5), ..PenPose::default() }));
        assert_eq!(PenPose { wheel: Some(f32::NAN), ..PenPose::default() }.sanitized(), PenPose::default());
        assert_eq!(PenPose { wheel: Some(1.5), ..PenPose::default() }.sanitized().wheel, Some(1.0));
    }
}
