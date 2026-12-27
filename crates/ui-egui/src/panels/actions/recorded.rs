//! The steps that Load Actions… makes of the steps of another app's action set (`.aia`) that were
//! recorded with values: which command and params the recorded values stand for.
//!
//! A step is found by its internal name, whatever its label, and each recorded value by its key: four
//! characters read as a big-endian number. A step comes in only when every value it was recorded with
//! is one described here, with the type, the unit and the range described here; any other step stands
//! for nothing, with no value filled in. The keys and values are the ones that these published
//! scripts write and name:
//! - Move ([`MOVE`]), Transparency's Clip ([`TRANSPARENCY`]) and Pathfinder's Crop ([`PATHFINDER`]):
//!   `SwapObjects.jsx`, `OpacityMaskClip.jsx` and `TrimMasks.jsx` of
//!   <https://github.com/creold/illustrator-scripts> (MIT);
//! - Pathfinder, Align, Expand, Change Case, Live Paint and Make/Release Clipping Mask
//!   ([`PATHFINDER`], [`ALIGN`], [`EXPAND`], [`CHANGE_CASE`], [`LIVE_PAINT`], [`LAYERS`]):
//!   `libraries/AI_PS_Library.js` of <https://github.com/alexander-ladygin/illustrator-scripts> (MIT);
//! - Scale ([`SCALE`]): <https://github.com/haigeplay3d/HGScripts> (MIT);
//! - Blend Options ([`BLEND`]): `packages/illustrator/src/blend.js` of
//!   <https://github.com/zachshallbetter/adobe-mcp> (MIT);
//! - Set Stroke, Clear Appearance and Release Compound Shape ([`STROKE`], [`APPEARANCE`],
//!   [`RELEASE_COMPOUND_SHAPE`]): `SmartStrokeSettings.jsx`, `SetStrokeAlignment.jsx`,
//!   `ClearAppearance.jsx` and `ReleaseEverything.jsx` of
//!   <https://github.com/swwwitch/illustrator-scripts> (each file MIT), and the miter limit
//!   `jsx/preflight.jsx` of <https://github.com/xuegao10036-sudo/yinqianjiancha> (MIT);
//! - a menu item ([`MENU_ITEM`]): `src/Preferences/ChangeUnits.jsx` of
//!   <https://github.com/vexyart/vexy-illustrator-scripts> (Apache-2.0).

use craft::automation::actions::ActionStep;
use serde_json::{Value, json};

/// The internal names of the steps read here, as the file format writes them.
pub(super) const SET_SELECTION: &str = "adobe_setSelection"; // brand-ok: the step's internal name in the file format
const MENU_ITEM: &str = "adobe_commandManager"; // brand-ok: the step's internal name in the file format
const MOVE: &str = "adobe_move"; // brand-ok: the step's internal name in the file format
const SCALE: &str = "adobe_scale"; // brand-ok: the step's internal name in the file format
const PATHFINDER: &str = "ai_plugin_pathfinder";
const ALIGN: &str = "ai_plugin_alignPalette";
const EXPAND: &str = "ai_plugin_expand";
const CHANGE_CASE: &str = "ai_plugin_changeCase";
const LIVE_PAINT: &str = "ai_plugin_planetx";
const LAYERS: &str = "ai_plugin_Layer";
const BLEND: &str = "ai_plugin_liveblend";
const TRANSPARENCY: &str = "ai_plugin_transparency";
const APPEARANCE: &str = "ai_plugin_appearance";
const STROKE: &str = "ai_plugin_setStroke";
const RELEASE_COMPOUND_SHAPE: &str = "ai_release_compound_shape";

/// The key that the four characters `name` spell.
const fn key(name: &[u8; 4]) -> i64 {
    u32::from_be_bytes(*name) as i64
}

/// The `/unit` of a length in points (`#Pxl`) and of a percentage (`#Prc`).
const POINTS: i64 = key(b"#Pxl");
const PERCENT: i64 = key(b"#Prc");

/// The most values a step read here is recorded with: a Set Stroke step has up to 12.
const MAX_STEP_VALUES: usize = 12;
/// The longest menu command string and menu item label looked up, in bytes.
const MAX_MENU_TEXT: usize = 1024;
/// The largest scale taken either way from 0, in percent (VectorCraft's own limit).
const MAX_SCALE: f64 = 100_000.0;
/// The most steps between the keys of a blend, the heaviest stroke in points, the largest miter
/// limit and the largest arrowhead scale in percent, as `object.blend.options`, `stroke.set` and
/// `stroke.setAdvanced` take them.
const MAX_BLEND_STEPS: i64 = 1000;
const MAX_WEIGHT: f64 = 1000.0;
const MAX_MITER: f64 = 500.0;
const MAX_ARROW_SCALE: f64 = 1000.0;

/// The recorded values of a step of `actionSet.read`'s answer.
struct Values<'a>(&'a [Value]);

impl<'a> Values<'a> {
    /// The values of `step`, when it has 1 to [`MAX_STEP_VALUES`] of them and all were kept.
    fn of(step: &'a Value) -> Option<Self> {
        let values = step.get("values").and_then(Value::as_array)?;
        let all_kept = step.get("params").and_then(Value::as_u64) == u64::try_from(values.len()).ok();
        ((1..=MAX_STEP_VALUES).contains(&values.len()) && all_kept).then_some(Self(values))
    }

    /// There are exactly `n` values. A step whose reader finds `n` different keys has no other value.
    fn are(&self, n: usize) -> Option<()> {
        (self.0.len() == n).then_some(())
    }

    fn has(&self, key: i64) -> bool {
        self.0.iter().any(|v| v.get("key").and_then(Value::as_i64) == Some(key))
    }

    /// The one value with `key`, when its type is `kind`.
    fn one(&self, key: i64, kind: &str) -> Option<&'a Value> {
        let mut found = self.0.iter().filter(|v| v.get("key").and_then(Value::as_i64) == Some(key));
        let v = found.next().filter(|v| v.get("type").and_then(Value::as_str) == Some(kind))?;
        found.next().is_none().then_some(v)
    }

    fn whole(&self, key: i64, kind: &str) -> Option<i64> {
        self.one(key, kind)?.get("value")?.as_i64()
    }

    /// A `boolean` that is 0 or 1.
    fn flag(&self, key: i64) -> Option<bool> {
        match self.whole(key, "boolean")? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// The value of an `enumerated` in `table`.
    fn choice<T: Copy>(&self, key: i64, table: &[(i64, T)]) -> Option<T> {
        let n = self.whole(key, "enumerated")?;
        table.iter().find(|(value, _)| *value == n).map(|(_, choice)| *choice)
    }

    /// A `ustring` that is UTF-8.
    fn text(&self, key: i64) -> Option<&'a str> {
        self.one(key, "ustring")?.get("value")?.as_str()
    }

    /// A `real` in `range`.
    fn real(&self, key: i64, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
        self.one(key, "real")?.get("value")?.as_f64().filter(|v| range.contains(v))
    }

    /// A `unit real` in `unit`, in `range`.
    fn measure(&self, key: i64, unit: i64, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
        let v = self.one(key, "unit real").filter(|v| v.get("unit").and_then(Value::as_i64) == Some(unit))?;
        v.get("value")?.as_f64().filter(|v| range.contains(v))
    }
}

/// Whether `flag` of `step`, a step of `actionSet.read`'s answer, is there and true.
fn set(step: &Value, flag: &str) -> bool {
    step.get(flag).and_then(Value::as_bool) == Some(true)
}

/// Whether `step`, a step of `actionSet.read`'s answer recorded with or without values, opens its
/// dialog during playback (`showDialog`). Change Case has no dialog to open, and its published source
/// writes the flag on every step, so there it says nothing.
pub(super) fn opens_dialog(step: &Value) -> bool {
    set(step, "showDialog") && step.get("name").and_then(Value::as_str) != Some(CHANGE_CASE)
}

/// The step that `step`, a step of `actionSet.read`'s answer that was recorded with values, stands
/// for, if it is one of those the module describes. `menu_label` gives the command a menu item's
/// label stands for, and `may_run` tells whether a menu item's command may be a step.
pub(super) fn recorded_step(step: &Value, menu_label: impl Fn(&str) -> Option<&'static str>, may_run: impl Fn(&str) -> bool) -> Option<ActionStep> {
    let name = step.get("name").and_then(Value::as_str)?;
    let v = &Values::of(step)?;
    let (command, params) = match name {
        SET_SELECTION => (super::SELECT_OBJECT_STEP, select_object(v)?),
        MENU_ITEM => (menu_item(v, menu_label, may_run)?, json!({})),
        MOVE => ("object.move", move_by(v, set(step, "firstQuadrant"))?),
        SCALE => ("object.scale", scale(v)?),
        PATHFINDER => (pathfinder(v)?, json!({})),
        ALIGN => ("object.align", align(v)?),
        EXPAND => ("object.expand", expand(v)?),
        CHANGE_CASE => ("type.changeCase", change_case(v)?),
        LIVE_PAINT => (live_paint(v)?, json!({})),
        LAYERS => (layers(v)?, json!({})),
        BLEND => ("object.blend.options", blend(v)?),
        TRANSPARENCY => ("transparency.setOpacityMask", opacity_mask(v)?),
        APPEARANCE => (appearance(v)?, json!({})),
        STROKE => ("stroke.set", stroke(v)?),
        RELEASE_COMPOUND_SHAPE => (release_compound_shape(v)?, json!({})),
        _ => return None,
    };
    Some(ActionStep::new(command, params))
}

/// The label of the menu item that `step` was recorded as ([`MENU_ITEM`]), if it has one to show.
pub(super) fn menu_item_label(step: &Value) -> Option<&str> {
    let item = step.get("name").and_then(Value::as_str) == Some(MENU_ITEM);
    let label = Values::of(step).filter(|_| item)?.text(key(b"lcnm"))?;
    (!label.trim().is_empty() && label.len() <= MAX_MENU_TEXT).then_some(label)
}

/// The params of a Select Object step ([`super::SELECT_OBJECT_STEP`]): exactly the note (`text`), as
/// [`super::select_object_params`] takes it (trimmed, not empty, at most 1,024 bytes), Whole Word
/// (`word`) and Case Sensitive (`case`).
fn select_object(v: &Values) -> Option<Value> {
    v.are(3)?;
    let params = json!({"note": v.text(key(b"text"))?, "caseSensitive": v.flag(key(b"case"))?, "wholeWord": v.flag(key(b"word"))?});
    let (note, case_sensitive, whole_word) = super::select_object_params(&params).ok()?;
    Some(json!({"note": note, "caseSensitive": case_sensitive, "wholeWord": whole_word}))
}

/// The command of a menu item: exactly its menu command string (`itnm`), its label (`lcnm`) and its
/// number in the app that saved it (`cmid`). The string says which item it is in any language; when it
/// is not one that `app.executeMenuCommand` takes, the item goes by its label. Fit to Artwork Bounds
/// needs the artboard it fits, which the step does not name.
fn menu_item(v: &Values, menu_label: impl Fn(&str) -> Option<&'static str>, may_run: impl Fn(&str) -> bool) -> Option<&'static str> {
    v.are(3)?;
    v.whole(key(b"cmid"), "integer")?;
    let (item, label) = (v.text(key(b"itnm"))?, v.text(key(b"lcnm"))?);
    if item.len() > MAX_MENU_TEXT || label.len() > MAX_MENU_TEXT {
        return None;
    }
    match vectorcraft_engine::script::dom::menu_command(item) {
        Some(id) => Some(id).filter(|id| *id != "artboard.fitToArt" && may_run(id)),
        None => menu_label(label),
    }
}

/// Move: exactly the distances to the right (`hozn`) and up (`vtcl`) in points, and Copy (`copy`). A
/// step recorded with rulers in the first quadrant is left out: which way its vertical distance goes is
/// not published.
fn move_by(v: &Values, first_quadrant: bool) -> Option<Value> {
    v.are(3)?;
    let far = vectorcraft_engine::MAX_COORD;
    let distance = |key| v.measure(key, POINTS, -far..=far);
    let (right, up, copy) = (distance(key(b"hozn"))?, distance(key(b"vtcl"))?, v.flag(key(b"copy"))?);
    // `0.0 - up` rather than `-up`, which is a negative zero for 0.
    (!first_quadrant).then(|| json!({"dx": right, "dy": 0.0 - up, "copy": copy}))
}

/// Scale: exactly Uniform (`unfm`) off, the horizontal (`hozn`) and vertical (`vtcl`) scales in
/// percent, neither giving a factor of 0 (which `object.scale` returns an error for), along the page's
/// axes, Scale Strokes (`line`) and Copy (`copy`). The values of a step with Uniform on are not
/// published, so it is left out. `pivot`, `guideBox` and `guideLines` are written because a step without
/// them plays as one saved before they were added: about the center of the turned bounding box, and with
/// ruler guides that could not be angled.
fn scale(v: &Values) -> Option<Value> {
    v.are(5)?;
    let percent = |key| v.measure(key, PERCENT, -MAX_SCALE..=MAX_SCALE);
    let (sx, sy) = (percent(key(b"hozn"))?, percent(key(b"vtcl"))?);
    vectorcraft_engine::cmd::scale_factors(sx, sy).ok()?;
    let (strokes, copy) = (v.flag(key(b"line"))?, v.flag(key(b"copy"))?);
    let params = json!({
        "sx": sx, "sy": sy, "basis": "page", "pivot": "page", "strokes": strokes, "copy": copy, "guideBox": true, "guideLines": true,
    });
    (!v.flag(key(b"unfm"))?).then_some(params)
}

/// Pathfinder: exactly the button (`name`).
fn pathfinder(v: &Values) -> Option<&'static str> {
    v.are(1)?;
    let buttons = [
        (0, "object.pathfinder.unite"),
        (1, "object.pathfinder.intersect"),
        (2, "object.pathfinder.exclude"),
        (3, "object.pathfinder.minusFront"),
        (4, "object.pathfinder.minusBack"),
        (5, "object.pathfinder.divide"),
        (6, "object.pathfinder.outline"),
        (7, "object.pathfinder.trim"),
        (8, "object.pathfinder.merge"),
        (9, "object.pathfinder.crop"),
    ];
    v.choice(key(b"name"), &buttons)
}

/// Align Objects: exactly the button (`type`). The step does not say what the objects align to, so
/// `object.align` finds it at playback (`to: "auto"`): the key object, the artboard for one selected
/// object, else the selection.
fn align(v: &Values) -> Option<Value> {
    v.are(1)?;
    let buttons = [
        (1, ("horizontal", "left")),
        (2, ("horizontal", "center")),
        (3, ("horizontal", "right")),
        (4, ("vertical", "top")),
        (5, ("vertical", "center")),
        (6, ("vertical", "bottom")),
    ];
    let (axis, edge) = v.choice(key(b"type"), &buttons)?;
    Some(json!({ axis: edge, "to": "auto" }))
}

/// Expand: exactly Object (`objt`), Fill (`fill`) and Stroke (`strk`), at least one of them on, and the
/// gradient option (`smth`) off. What that option on makes of a gradient is not published, so a step
/// with it on is left out.
fn expand(v: &Values) -> Option<Value> {
    v.are(4)?;
    let (object, fill, stroke) = (v.flag(key(b"objt"))?, v.flag(key(b"fill"))?, v.flag(key(b"strk"))?);
    let gradient = v.flag(key(b"smth"))?;
    ((object || fill || stroke) && !gradient).then(|| json!({"object": object, "fill": fill, "stroke": stroke}))
}

/// Change Case: exactly the case (`type`).
fn change_case(v: &Values) -> Option<Value> {
    v.are(1)?;
    let case = v.choice(key(b"type"), &[(0, "upper"), (1, "lower"), (2, "title"), (3, "sentence")])?;
    Some(json!({ "case": case }))
}

/// Live Paint: exactly the menu item (`menu`), Make, Release or Expand.
fn live_paint(v: &Values) -> Option<&'static str> {
    v.are(1)?;
    v.choice(key(b"menu"), &[(1, "livePaint.make"), (2, "livePaint.release"), (4, "livePaint.expand")])
}

/// The Layers panel's Make/Release Clipping Mask: exactly the number of the panel's menu item (`muid`)
/// and its label (`name`).
fn layers(v: &Values) -> Option<&'static str> {
    v.are(2)?;
    v.text(key(b"name"))?;
    (v.whole(key(b"muid"), "integer")? == 18).then_some("layer.clippingMask.toggle")
}

/// Blend Options with Specified Steps: exactly that menu value (`menu`), the number of steps (`step`)
/// and the orientation (`rota`). The other spacings' values are not published.
fn blend(v: &Values) -> Option<Value> {
    v.are(3)?;
    let spacing = v.choice(key(b"menu"), &[(5, "steps")])?;
    let steps = v.whole(key(b"step"), "integer").filter(|n| (1..=MAX_BLEND_STEPS).contains(n))?;
    let orientation = v.choice(key(b"rota"), &[(0, "page"), (1, "path")])?;
    Some(json!({"spacing": spacing, "steps": steps, "orientation": orientation}))
}

/// The Transparency panel's Clip: exactly whether it is on (`clip`).
fn opacity_mask(v: &Values) -> Option<Value> {
    v.are(1)?;
    Some(json!({"clip": v.flag(key(b"clip"))?}))
}

/// The Appearance panel's Clear Appearance: exactly that menu value (`menu`).
fn appearance(v: &Values) -> Option<&'static str> {
    v.are(1)?;
    v.choice(key(b"menu"), &[(6, "appearance.clear")])
}

/// Release Compound Shape: exactly the value 0 (`rlse`).
fn release_compound_shape(v: &Values) -> Option<&'static str> {
    v.are(1)?;
    (v.whole(key(b"rlse"), "integer")? == 0).then_some("object.compoundShape.release")
}

/// An arrowhead's name says that the end has none, in the languages whose name for it is published.
fn no_arrowhead(name: &str) -> bool {
    matches!(name, "[None]" | "[なし]")
}

/// Set Stroke: any of the weight in points (`wdth`), the cap (`cap.`), the join (`join`), the miter
/// limit (`mter`), the alignment (`algn`), no dashes (0 dash lengths, `dlen`, with the dash alignment
/// `dadj` that then draws nothing) and no arrowheads (`ahd1` and `ahd2`, with their scales `asc1` and
/// `asc2`, which then draw nothing, and the tip alignment `ahal`). A step with dash lengths or with an
/// arrowhead is left out, and so is one with no arrowheads and no weight: `stroke.set` gives an object
/// without a stroke a black one for it.
fn stroke(v: &Values) -> Option<Value> {
    let mut params = serde_json::Map::new();
    // Each key found is a different one, so as many keys as values means that every value was read.
    let mut read = 0;
    let mut found = |key: i64| {
        let has = v.has(key);
        read += usize::from(has);
        has
    };
    if found(key(b"wdth")) {
        params.insert("weight".into(), json!(v.measure(key(b"wdth"), POINTS, 0.0..=MAX_WEIGHT)?));
    }
    if found(key(b"cap.")) {
        params.insert("cap".into(), json!(v.choice(key(b"cap."), &[(0, "butt"), (1, "round"), (2, "square")])?));
    }
    if found(key(b"join")) {
        params.insert("join".into(), json!(v.choice(key(b"join"), &[(0, "miter"), (1, "round"), (2, "bevel")])?));
    }
    if found(key(b"mter")) {
        params.insert("miterLimit".into(), json!(v.real(key(b"mter"), 1.0..=MAX_MITER)?));
    }
    if found(key(b"algn")) {
        params.insert("align".into(), json!(v.choice(key(b"algn"), &[(0, "center"), (1, "inside"), (2, "outside")])?));
    }
    let no_dashes = found(key(b"dlen"));
    if no_dashes {
        (v.whole(key(b"dlen"), "integer")? == 0).then_some(())?;
        params.insert("dash".into(), Value::Null);
    }
    if found(key(b"dadj")) {
        v.flag(key(b"dadj")).filter(|_| no_dashes)?;
    }
    let mut no_arrowheads = 0;
    for (head, param) in [(key(b"ahd1"), "startArrow"), (key(b"ahd2"), "endArrow")] {
        if found(head) {
            v.text(head).filter(|name| no_arrowhead(name) && v.has(key(b"wdth")))?;
            params.insert(param.into(), Value::Null);
            no_arrowheads += 1;
        }
    }
    for scale in [key(b"asc1"), key(b"asc2")] {
        if found(scale) {
            v.real(scale, 1.0..=MAX_ARROW_SCALE).filter(|_| no_arrowheads == 2)?;
        }
    }
    if found(key(b"ahal")) {
        params.insert("arrowAlign".into(), json!(v.choice(key(b"ahal"), &[(0, "tip"), (1, "extend")])?));
    }
    (read == v.0.len() && !params.is_empty()).then_some(Value::Object(params))
}
