//! Panel plug-ins: a plug-in of kind `panel` has a panel of its own. It declares what the panel
//! shows, and answers each event of the panel (it opened, a button was clicked, a field was set, a
//! file was picked, the selection changed) with what the panel shows now, what it keeps until its
//! next event and the host commands to run.
//!
//! A plug-in still keeps nothing between runs: each event runs a fresh instance, as a filter's run
//! does. The host keeps the panel's `state` (at most [`MAX_STATE`] bytes of JSON) and hands it back
//! with the next event, as it keeps a filter's `documentData`. The commands are the host's own
//! (`shape.rectangle`, `object.group`…): which of them a panel may run is the host's to decide, so
//! this crate leaves them unchecked.

use serde_json::{Value, json};

use crate::objects::declined;
use crate::{Error, InputKind, Kind, Plugin, Result};

/// Largest state a panel keeps between its events, in bytes of JSON.
pub const MAX_STATE: usize = 4 << 20;

/// Most commands one event runs.
pub const MAX_COMMANDS: usize = 256;

/// Longest field id an event names, in bytes.
pub const MAX_TARGET: usize = 64;

/// Largest file a `file` event hands a panel, in bytes.
pub const MAX_FILE: usize = 4 << 20;

/// Longest file name a `file` event gives, in bytes of UTF-8 (a name of 255 characters, as file
/// systems allow, takes up to 765 of them).
pub const MAX_FILE_NAME: usize = 1024;

/// Most items one panel takes, including the items in folded groups.
pub const MAX_ITEMS: usize = 500;

/// How deeply the rows and groups of one panel nest.
pub const MAX_DEPTH: usize = 6;

/// Longest label an explicitly requested numeric slider takes, in characters.
pub const MAX_SLIDER_LABEL: usize = 256;

/// A panel slider's validated bounds and stepping policy, shared by decoding and rendering.
#[derive(Clone, Debug, PartialEq)]
pub struct NumericSlider {
    /// A finite, nonempty range. Integer sliders contain only exactly representable whole numbers.
    pub range: std::ops::RangeInclusive<f64>,
    /// The explicit step; an integer slider always steps by at least one whole number.
    pub step: Option<f64>,
    /// Whether typed values are whole numbers.
    pub integer: bool,
}

/// Parses an explicitly requested `widget: "slider"`. Other items retain their existing behavior.
/// A malformed slider is refused before the host accepts the answer's commands or state.
pub fn numeric_slider(item: &Value) -> Result<Option<NumericSlider>> {
    if item.get("widget").and_then(Value::as_str) != Some("slider") {
        return Ok(None);
    }
    let bad = |why: &str| Error::Output(format!("panel slider: {why}"));
    let integer = match item.get("type").and_then(Value::as_str) {
        Some("number") => false,
        Some("int") => true,
        _ => return Err(bad("only a number or int item can request a slider")),
    };
    let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
    if id.trim().is_empty() || id.len() > MAX_TARGET || id.chars().any(char::is_control) {
        return Err(bad("id must be 1-64 printable bytes"));
    }
    if let Some(label) = item.get("label") {
        let label = label.as_str().ok_or_else(|| bad("label must be text"))?;
        if !label.is_empty() && (label.trim().is_empty() || label.chars().count() > MAX_SLIDER_LABEL || label.chars().any(char::is_control)) {
            return Err(bad("label must be at most 256 printable characters, or empty to use the id"));
        }
    }
    let bound = |key| item.get(key).and_then(Value::as_f64).filter(|n| n.is_finite()).ok_or_else(|| bad("min and max must be finite numbers"));
    let (mut min, mut max) = (bound("min")?, bound("max")?);
    if integer {
        const EXACT_INT: f64 = (1_u64 << 53) as f64;
        if min < -EXACT_INT || max > EXACT_INT {
            return Err(bad("an int slider's bounds must be within the exactly representable whole numbers, -2^53 to 2^53"));
        }
        min = min.ceil();
        max = max.floor();
    }
    if min >= max || !(max - min).is_finite() {
        return Err(bad("min and max must hold a finite increasing range; an int slider needs at least two whole numbers"));
    }
    let step = match item.get("step") {
        None => integer.then_some(1.0),
        Some(value) => {
            let step = value.as_f64().filter(|n| n.is_finite() && *n > 0.0).ok_or_else(|| bad("step must be a finite positive number"))?;
            Some(if integer { step.round().max(1.0) } else { step })
        }
    };
    if step.is_some_and(|step| !((max - min) / step).is_finite()) {
        return Err(bad("step is too small for the range"));
    }
    Ok(Some(NumericSlider { range: min..=max, step, integer }))
}

/// Validates new slider descriptions only among the items the existing renderer takes.
fn validate_sliders(parent: &Value, depth: usize, budget: &mut usize) -> Result<()> {
    let Some(items) = parent.get("items").and_then(Value::as_array) else { return Ok(()) };
    for item in items {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        numeric_slider(item)?;
        if depth < MAX_DEPTH && matches!(item.get("type").and_then(Value::as_str), Some("row" | "group")) {
            validate_sliders(item, depth + 1, budget)?;
        }
    }
    Ok(())
}

/// What happened in a panel.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The panel opened: the plug-in says what it shows.
    Open,
    /// Button `target` was clicked.
    Click { target: String },
    /// Field `target` was set to `value`.
    Change { target: String, value: Value },
    /// A file was picked with file field `target`: its `name`, without its folder, and its bytes,
    /// base64 encoded. The host reads the file and checks the base64 (this crate has no base64 of
    /// its own); the plug-in never learns where the file is.
    File { target: String, name: String, data_base64: String },
    /// The selection changed: another document came to the front, or other objects, or other
    /// anchors or segments of them, were selected.
    /// Only a panel that asks for it in its manifest ([`crate::PanelEvent::Selection`]) is sent it,
    /// and its answer runs no commands (the host refuses them): commands that select would send it
    /// again.
    Selection,
    /// The active document or its settled persistent content changed. Its answer runs no commands.
    Document,
    /// The interface theme changed. Its answer runs no commands.
    Theme { dark: bool },
}

impl Event {
    /// The event `v` describes: `{"type": "open"}`, `{"type": "click", "target"}`,
    /// `{"type": "change", "target", "value"}`, `{"type": "file", "target", "name", "dataBase64"}`
    /// `{"type": "selection"}`, `{"type": "document"}` or `{"type": "theme", "dark"}`.
    pub fn parse(v: &Value) -> std::result::Result<Event, String> {
        let target = || match v.get("target").and_then(Value::as_str) {
            Some(t) if !t.is_empty() && t.len() <= MAX_TARGET => Ok(t.to_string()),
            _ => Err(format!("`event.target` must name the field, in 1-{MAX_TARGET} bytes")),
        };
        match v.get("type").and_then(Value::as_str) {
            Some("open") => Ok(Event::Open),
            Some("click") => Ok(Event::Click { target: target()? }),
            Some("change") => Ok(Event::Change { target: target()?, value: v.get("value").cloned().unwrap_or(Value::Null) }),
            Some("file") => {
                let target = target()?;
                let name = match v.get("name").and_then(Value::as_str) {
                    Some(n) if !n.is_empty() && n.len() <= MAX_FILE_NAME && !n.contains(['/', '\\', '\0']) => n.to_string(),
                    _ => return Err(format!("`event.name` must be the file's name, without its folder, in 1-{MAX_FILE_NAME} bytes")),
                };
                // Four characters for every three bytes, the last group padded.
                let data_base64 = match v.get("dataBase64").and_then(Value::as_str) {
                    Some(d) if d.len() <= MAX_FILE.div_ceil(3) * 4 => d.to_string(),
                    Some(_) => return Err(format!("the file is larger than {MAX_FILE} bytes")),
                    None => return Err("`event.dataBase64` must be the file's bytes, base64 encoded".into()),
                };
                Ok(Event::File { target, name, data_base64 })
            }
            Some("selection") => Ok(Event::Selection),
            Some("document") => Ok(Event::Document),
            Some("theme") => {
                let dark = v.get("dark").and_then(Value::as_bool).ok_or_else(|| "`event.dark` must be a boolean".to_string())?;
                Ok(Event::Theme { dark })
            }
            _ => Err("`event.type` must be \"open\", \"click\", \"change\", \"file\", \"selection\", \"document\" or \"theme\"".into()),
        }
    }

    /// The event as the plug-in is given it.
    pub fn to_json(&self) -> Value {
        match self {
            Event::Open => json!({"type": "open"}),
            Event::Click { target } => json!({"type": "click", "target": target}),
            Event::Change { target, value } => json!({"type": "change", "target": target, "value": value}),
            Event::File { target, name, data_base64 } => json!({"type": "file", "target": target, "name": name, "dataBase64": data_base64}),
            Event::Selection => json!({"type": "selection"}),
            Event::Document => json!({"type": "document"}),
            Event::Theme { dark } => json!({"type": "theme", "dark": dark}),
        }
    }
}

/// What a panel is given with an event.
#[derive(Clone, Debug, PartialEq)]
pub struct Given<'a> {
    pub event: &'a Event,
    /// What it kept at its last event (`null` before it keeps anything).
    pub state: &'a Value,
    /// The panel's fields as they are, by field id.
    pub values: &'a Value,
    /// The document and the ids of the selected objects (`None` without a document, or without
    /// `doc.read`): the panel is given their paths and compound paths, and the objects of the kinds
    /// its manifest's `inputs` lists, as a filter is given them
    /// ([`crate::objects::encode_input_picked`]), within what is left of its input allowance.
    pub objects: Option<(&'a vectorcraft_doc::Document, &'a [vectorcraft_doc::NodeId])>,
    /// The document's selection, whose picked anchors and segments the objects come with.
    pub selection: Option<&'a vectorcraft_doc::Selection>,
    /// What it keeps with the active document (`null` without one, or when it keeps nothing).
    pub document_data: Value,
}

/// A host command a panel asks to run.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub command: String,
    pub params: Value,
}

/// What a panel answered.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// What the panel shows now, which the host draws.
    pub panel: Value,
    /// What it keeps until its next event: `None` keeps what it kept, `Some(null)` forgets it.
    pub state: Option<Value>,
    /// The host commands to run, in order.
    pub commands: Vec<Command>,
}

/// Runs panel `plugin` on the event `given` describes.
pub fn run(plugin: &Plugin, given: Given) -> Result<Answer> {
    let m = plugin.manifest();
    if m.kind != Kind::Panel {
        return Err(Error::Params(format!("`{}` is a {}, not a panel", m.id, m.kind.name())));
    }
    let mut params = Value::Object(m.resolve_params(&Value::Null)?);
    params["_context"] = json!({"mode": "panel", "documentData": given.document_data});
    let params = serde_json::to_vec(&params).map_err(|e| Error::Params(e.to_string()))?;
    // The input and the parameters may use half the plug-in's memory together, as a filter's do.
    let capacity = (plugin.limits().max_memory_bytes / 2).min(i32::MAX as usize).saturating_sub(params.len());
    let input = input(&given, &m.input_kinds(), capacity)?;
    decode(&plugin.run(&input, &params)?)
}

/// The input of panel event `given`: `{"event", "state", "values", "objects"}`, its objects
/// written one at a time within `capacity` bytes of input in all. A selection past that is a
/// [`Error::Limit`], before the rest of it is written.
fn input(given: &Given, kinds: &[InputKind], capacity: usize) -> Result<Vec<u8>> {
    let head = json!({"event": given.event.to_json(), "state": given.state, "values": given.values});
    let mut input = serde_json::to_vec(&head).map_err(|e| Error::Params(e.to_string()))?;
    // The encoder counts 14 bytes for `{"objects":[]}`; written into the input in place of its
    // closing `}`, the list and `,"objects":` add 13 to it.
    let room = capacity.saturating_sub(input.len()).saturating_add(1);
    let objects = match given.objects {
        Some((doc, ids)) => crate::objects::encode_input_picked(doc, ids, kinds, given.selection, room)?.0,
        None => b"{\"objects\":[]}".to_vec(),
    };
    // `{"objects":[…]}` becomes the last member of the input.
    let list = objects.strip_prefix(b"{\"objects\":").and_then(|b| b.strip_suffix(b"}")).ok_or_else(|| Error::Params("objects".into()))?;
    input.pop();
    input.extend_from_slice(b",\"objects\":");
    input.extend_from_slice(list);
    input.push(b'}');
    Ok(input)
}

/// A panel's output: `{"panel": {…}, "state"?: …, "commands"?: [{"command", "params"?}]}`, or
/// `{"error": "…"}` to decline with a message for the user.
pub fn decode(bytes: &[u8]) -> Result<Answer> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| Error::Output(format!("not JSON: {e}")))?;
    if let Some(e) = declined(&v) {
        return Err(e);
    }
    let panel = v.get("panel").filter(|p| p.is_object()).cloned().ok_or_else(|| Error::Output("expected {\"panel\": {…}}".into()))?;
    let mut budget = MAX_ITEMS;
    validate_sliders(&panel, 0, &mut budget)?;
    let state = v.get("state").cloned();
    if let Some(s) = &state {
        let size = serde_json::to_vec(s).map_or(usize::MAX, |b| b.len());
        if size > MAX_STATE {
            return Err(Error::Output(format!("`state` is {size} bytes of JSON; at most {MAX_STATE}")));
        }
    }
    let commands = match v.get("commands") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) if list.len() <= MAX_COMMANDS => list.iter().enumerate().map(|(i, c)| command(i, c)).collect::<Result<_>>()?,
        Some(Value::Array(_)) => return Err(Error::Output(format!("at most {MAX_COMMANDS} `commands`"))),
        Some(_) => return Err(Error::Output("`commands` must be a list".into())),
    };
    Ok(Answer { panel, state, commands })
}

/// Command `i` of a panel's output: `{"command": "<id>", "params"?: {…}}`.
fn command(i: usize, c: &Value) -> Result<Command> {
    let bad = |why: &str| Error::Output(format!("commands[{i}]: {why}"));
    let id = c.get("command").and_then(Value::as_str).filter(|id| !id.is_empty()).ok_or_else(|| bad("expected {\"command\": \"<id>\"}"))?;
    let params = match c.get("params") {
        None | Some(Value::Null) => json!({}),
        Some(p @ Value::Object(_)) => p.clone(),
        Some(_) => return Err(bad("`params` must be an object")),
    };
    Ok(Command { command: id.to_string(), params })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_open_click_or_change() {
        assert_eq!(Event::parse(&json!({"type": "open"})), Ok(Event::Open));
        assert_eq!(Event::parse(&json!({"type": "selection"})), Ok(Event::Selection));
        assert_eq!(Event::Selection.to_json(), json!({"type": "selection"}));
        assert_eq!(Event::parse(&json!({"type": "click", "target": "add"})), Ok(Event::Click { target: "add".into() }));
        let change = Event::parse(&json!({"type": "change", "target": "width", "value": 40})).unwrap();
        assert_eq!(change, Event::Change { target: "width".into(), value: json!(40) });
        assert_eq!(change.to_json(), json!({"type": "change", "target": "width", "value": 40}));
        let long = "x".repeat(MAX_TARGET + 1);
        for bad in [
            json!(null),
            json!({}),
            json!({"type": "drag"}),
            json!({"type": "click"}),
            json!({"type": "click", "target": ""}),
            json!({"type": "change", "target": long}),
        ] {
            assert!(Event::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_file_event_gives_the_name_and_the_bytes() {
        let v = json!({"type": "file", "target": "pick", "name": "data.csv", "dataBase64": "YSxi"});
        let file = Event::parse(&v).unwrap();
        assert_eq!(file, Event::File { target: "pick".into(), name: "data.csv".into(), data_base64: "YSxi".into() });
        assert_eq!(file.to_json(), v);
        // An empty file is a file.
        assert!(Event::parse(&json!({"type": "file", "target": "pick", "name": "empty.txt", "dataBase64": ""})).is_ok());
        let big = "A".repeat(MAX_FILE.div_ceil(3) * 4 + 4);
        let e = Event::parse(&json!({"type": "file", "target": "pick", "name": "big.bin", "dataBase64": big})).unwrap_err();
        assert!(e.contains("larger than"), "{e}");
        for bad in [
            json!({"type": "file", "name": "a.csv", "dataBase64": ""}),
            json!({"type": "file", "target": "pick", "dataBase64": ""}),
            json!({"type": "file", "target": "pick", "name": "", "dataBase64": ""}),
            json!({"type": "file", "target": "pick", "name": "/Users/me/a.csv", "dataBase64": ""}),
            json!({"type": "file", "target": "pick", "name": "..\\a.csv", "dataBase64": ""}),
            json!({"type": "file", "target": "pick", "name": "x".repeat(MAX_FILE_NAME + 1), "dataBase64": ""}),
            json!({"type": "file", "target": "pick", "name": "a.csv"}),
            json!({"type": "file", "target": "pick", "name": "a.csv", "dataBase64": [1, 2]}),
        ] {
            assert!(Event::parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn output_is_the_panel_its_state_and_commands_or_a_decline() {
        let out = decode(br#"{"panel": {"items": []}, "state": {"n": 1}, "commands": [{"command": "shape.rectangle", "params": {"width": 5}}, {"command": "object.group"}]}"#).unwrap();
        assert_eq!(out.panel, json!({"items": []}));
        assert_eq!(out.state, Some(json!({"n": 1})));
        assert_eq!(
            out.commands,
            vec![
                Command { command: "shape.rectangle".into(), params: json!({"width": 5}) },
                Command { command: "object.group".into(), params: json!({}) },
            ]
        );
        // No state keeps the last one; null forgets it.
        let out = decode(br#"{"panel": {}}"#).unwrap();
        assert_eq!((out.state, out.commands), (None, vec![]));
        assert_eq!(decode(br#"{"panel": {}, "state": null}"#).unwrap().state, Some(Value::Null));
        assert_eq!(decode(br#"{"error": "No\nselection."}"#), Err(Error::Failed("Noselection.".into())));
        for bad in [
            &b"not json"[..],
            b"[]",
            b"{}",
            br#"{"panel": []}"#,
            br#"{"panel": {}, "commands": {}}"#,
            br#"{"panel": {}, "commands": [{}]}"#,
            br#"{"panel": {}, "commands": [{"command": ""}]}"#,
            br#"{"panel": {}, "commands": [{"command": "x", "params": [1]}]}"#,
        ] {
            assert!(matches!(decode(bad), Err(Error::Output(_))), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn state_and_commands_are_capped() {
        let big = "x".repeat(MAX_STATE);
        assert!(matches!(decode(json!({"panel": {}, "state": big}).to_string().as_bytes()), Err(Error::Output(_))));
        let many: Vec<Value> = (0..=MAX_COMMANDS).map(|_| json!({"command": "select.none"})).collect();
        assert!(matches!(decode(json!({"panel": {}, "commands": many}).to_string().as_bytes()), Err(Error::Output(_))));
    }

    /// An explicitly requested slider is validated before the answer can carry commands or state into the host.
    #[test]
    fn malformed_numeric_sliders_are_refused_before_an_answer_is_accepted() {
        let item = json!({"type": "number", "id": "amount", "label": "Amount", "widget": "slider", "min": 0, "max": 10});
        let output = |item: Value| {
            json!({"panel": {"items": [{"type": "group", "label": "Folded", "open": false, "items": [item]}]},
                "state": {"approved": true}, "commands": [{"command": "shape.rectangle"}]})
            .to_string()
        };
        assert!(decode(output(item.clone()).as_bytes()).is_ok(), "the ordinary declared numeric slider is a valid control");
        let mut plain = item.clone();
        plain.as_object_mut().unwrap().remove("widget");
        plain["min"] = json!(10);
        plain["max"] = json!(1);
        assert!(decode(output(plain).as_bytes()).is_ok(), "existing number-only rows retain their previous range contract");
        let mut accepted = Vec::new();
        for (key, bad) in [
            ("type", json!("string")),
            ("id", json!("")),
            ("id", json!("x".repeat(MAX_TARGET + 1))),
            ("label", json!("x".repeat(257))),
            ("min", Value::Null),
            ("min", json!(10)),
            ("min", json!(11)),
            ("step", json!(0)),
            ("step", json!(-1)),
            ("step", json!(1e-310)),
            ("step", json!("fast")),
        ] {
            let mut invalid = item.clone();
            let case = format!("{key}={bad}");
            invalid[key] = bad;
            if decode(output(invalid).as_bytes()).is_ok() {
                accepted.push(case);
            }
        }
        for (min, max) in [(-1e308, 1e308), (1.2, 1.8), (1.2, 2.8), (1e20, 2e20)] {
            let mut invalid = item.clone();
            invalid["type"] = json!(if min == -1e308 { "number" } else { "int" });
            invalid["min"] = json!(min);
            invalid["max"] = json!(max);
            if decode(output(invalid).as_bytes()).is_ok() {
                accepted.push(format!("range={min}..{max}"));
            }
        }
        assert!(accepted.is_empty(), "unusable numeric sliders became executable answers: {accepted:?}");
    }

    /// The input carries the event, state, values and selected paths; a selection past the input
    /// allowance is a limit error, not an input that is cut short or built whole first.
    #[test]
    fn a_panel_input_holds_the_selection_within_its_allowance() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::{Appearance, Document, Node};
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let ids: Vec<_> = (0..20)
            .map(|i| {
                let x = f64::from(i) * 5.0;
                let square = SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 4.0, 0.0), Point::new(x + 4.0, 4.0)], true);
                let n = Node::path(d.alloc_id(), PathData::single(square), Appearance::default());
                d.insert(Some(layer), usize::MAX, n).unwrap()
            })
            .collect();
        let (event, state, values) = (Event::Open, json!({"k": 1}), json!({"width": 40}));
        let given = Given { event: &event, state: &state, values: &values, objects: Some((&d, &ids)), selection: None, document_data: Value::Null };
        let whole = input(&given, &[], usize::MAX).unwrap();
        let v: Value = serde_json::from_slice(&whole).unwrap();
        assert_eq!((&v["event"], &v["state"], &v["values"]), (&json!({"type": "open"}), &state, &values));
        assert_eq!(v["objects"].as_array().map(Vec::len), Some(20), "{v}");
        assert_eq!(input(&given, &[], whole.len()).unwrap(), whole, "an input that just fits is whole");
        let short = input(&given, &[], whole.len() - 1);
        assert!(matches!(short, Err(Error::Limit(_))), "{short:?}");
        let none = Given { objects: None, ..given };
        let v: Value = serde_json::from_slice(&input(&none, &[], usize::MAX).unwrap()).unwrap();
        assert_eq!(v["objects"], json!([]));
    }
}
