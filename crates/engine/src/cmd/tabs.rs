//! Window → Type → Tabs: tab stops of the selected text objects' paragraphs.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, TabAlign, TabStop};

use super::typecmd::{ParaSpans, TextRange, refresh_bounds, text_targets};
use super::{CommandSpec, Result, Session, bad, cmd, has_selection};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "text.tabs.set",
            "Set Tab Stops",
            ["Window", "Tabs"],
            None,
            "{stops: [{position: pt, align?: left|center|right|decimal, leader?: \". \", alignOn?: \".\"}], ids?|id?, start?: byte, end?: byte, typeSelection?: bool = false (as text.setFormat)} replace the tab stops of the selected text (with a range: of the paragraphs it touches; without: of the paragraphs that text.setFormat would change); at most 256 stops, or no more than each targeted paragraph already holds, positions 0..=100000 pt; supplied align, leader and alignOn must be strings, a leader has at most 8 characters and alignOn exactly one; stops are sorted by position, and of stops at one position the first given is kept",
            has_selection,
            set
        ),
        cmd!(
            query "text.tabs.get",
            "Tab Stops",
            [],
            None,
            "{ids?|id?, start?: byte} → {stops} of the first selected text object (its paragraph at `start`; default the first)",
            has_selection,
            get
        ),
        cmd!(
            "text.tabs.clear",
            "Clear All Tabs",
            ["Window", "Tabs"],
            None,
            "{ids?|id?, start?: byte, end?: byte, typeSelection?: bool = false (as text.setFormat)}",
            has_selection,
            |s, p| apply(s, p, vec![], "Clear All Tabs")
        ),
    ]
}

fn parse_stops(p: &Value) -> Result<Vec<TabStop>> {
    const C: &str = "text.tabs.set";
    let arr = p.get("stops").and_then(Value::as_array).ok_or_else(|| bad(C, "missing stops"))?;
    let mut stops = vec![];
    for s in arr {
        let position = s.get("position").and_then(Value::as_f64).ok_or_else(|| bad(C, "each stop needs a position"))?;
        if !(0.0..=TabStop::MAX_POSITION).contains(&position) {
            return Err(bad(C, "positions must be between 0 and 100000 pt"));
        }
        let align = match s.get("align") {
            None | Some(Value::Null) => "left",
            Some(Value::String(value)) => value.as_str(),
            Some(_) => return Err(bad(C, "`align` must be a string")),
        };
        let align = match align.to_ascii_lowercase().as_str() {
            "left" => TabAlign::Left,
            "center" | "centre" => TabAlign::Center,
            "right" => TabAlign::Right,
            "decimal" => TabAlign::Decimal,
            other => return Err(bad(C, format!("unknown align `{other}`"))),
        };
        let leader = match s.get("leader") {
            None | Some(Value::Null) => "",
            Some(Value::String(value)) => value.as_str(),
            Some(_) => return Err(bad(C, "`leader` must be a string")),
        };
        let (label, max) = ("`leader`", TabStop::MAX_LEADER);
        if leader.chars().count() > max {
            return Err(bad(C, format!("{label} must be at most {max} characters")));
        }
        let align_on = match s.get("alignOn") {
            None | Some(Value::Null) => '.',
            Some(Value::String(value)) => {
                let mut chars = value.chars();
                let c = chars.next().ok_or_else(|| bad(C, "`alignOn` cannot be empty"))?;
                if chars.next().is_some() {
                    let label = "`alignOn`";
                    return Err(bad(C, format!("{label} must be one character")));
                }
                c
            }
            Some(_) => return Err(bad(C, "`alignOn` must be a string")),
        };
        stops.push(TabStop { position, align, leader: leader.to_string(), align_on });
    }
    stops.sort_by(|a, b| a.position.total_cmp(&b.position));
    stops.dedup_by(|a, b| (a.position - b.position).abs() < 1e-6);
    Ok(stops)
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    // More than the limit is taken only when every targeted paragraph already holds at least as
    // many stops, so a paragraph that holds more can still lose them one at a time. The supplied
    // list is counted before it is read.
    let max = TabStop::MAX_STOPS;
    let supplied = p.get("stops").and_then(Value::as_array).map_or(0, Vec::len);
    if supplied > max && supplied > fewest_held(s, p)? {
        return Err(bad("text.tabs.set", format!("at most {max} tab stops")));
    }
    let stops = parse_stops(p)?;
    apply(s, p, stops, "Tab Stops")
}

/// The fewest tab stops a paragraph that `text.tabs.set` with `p` targets holds (0 with none).
fn fewest_held(s: &Session, p: &Value) -> Result<usize> {
    let ids = text_targets(s, p, "text.tabs.set")?;
    let range = TextRange::parse(p, "text.tabs.set")?;
    let doc = &s.doc()?.doc;
    let spans = ParaSpans::new(doc, &ids, range);
    let mut fewest: Option<usize> = None;
    for id in &ids {
        if let Some(NodeKind::Text(t)) = doc.node(*id).map(|node| &node.kind) {
            let held = match spans.of(*id, t) {
                None => t.para_styles().map(|pa| pa.tabs.len()).min(),
                Some(r) => r.map(|i| t.para_at(i).tabs.len()).min(),
            };
            fewest = match (fewest, held) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
    }
    Ok(fewest.unwrap_or(0))
}

fn apply(s: &mut Session, p: &Value, stops: Vec<TabStop>, label: &str) -> Result<Value> {
    let ids = text_targets(s, p, "text.tabs.set")?;
    let range = TextRange::parse(p, "text.tabs.set")?;
    let n = stops.len();
    // A typing session ends here as `s.edit` would end it, whether or not the stops then change:
    // the typing is its own undo step.
    if !s.previewing && super::typing_in_progress(s) {
        super::settle_interaction(s)?;
    }
    // Every targeted paragraph already holds these stops: no edit and no undo step.
    let doc = &s.doc()?.doc;
    let spans = ParaSpans::new(doc, &ids, range);
    let unchanged = ids.iter().all(|id| match doc.node(*id).map(|node| &node.kind) {
        Some(NodeKind::Text(t)) => match spans.of(*id, t) {
            None => t.para_styles().all(|pa| pa.tabs == stops),
            Some(mut r) => r.all(|i| t.para_at(i).tabs == stops),
        },
        _ => true,
    });
    if unchanged {
        return Ok(json!({ "stops": n }));
    }
    s.edit(label, |d, _| {
        for id in &ids {
            if let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) {
                let span = spans.of(*id, t);
                t.edit_paras(span, |pa| pa.tabs = stops.clone());
                refresh_bounds(t);
            }
        }
        Ok(())
    })?;
    Ok(json!({ "stops": n }))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = text_targets(s, p, "text.tabs.get")?;
    let range = TextRange::parse(p, "text.tabs.get")?;
    let st = s.doc()?;
    let tabs = ids.iter().find_map(|id| match st.doc.node(*id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => Some(t.para_at(range.map_or(0, |r| r.paras(t).start)).tabs.clone()),
        _ => None,
    });
    Ok(json!({ "stops": serde_json::to_value(tabs.unwrap_or_default()).unwrap_or(Value::Null) }))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Session;

    #[test]
    fn supplied_tab_stop_fields_require_strings() {
        for stop in [json!({"position": 40, "align": false}), json!({"position": 40, "leader": 1}), json!({"position": 40, "alignOn": ""})] {
            assert!(super::parse_stops(&json!({"stops": [stop.clone()]})).is_err(), "accepted {stop}");
        }
    }

    /// A leader of more than eight characters, an `alignOn` of more than one character and a list
    /// of more than 256 stops are errors, not cut short.
    #[test]
    fn long_leaders_long_align_on_and_too_many_stops_are_errors() {
        let err = |stops: Value| super::parse_stops(&json!({ "stops": stops })).unwrap_err().to_string();
        assert!(err(json!([{"position": 40, "leader": "123456789"}])).contains("`leader` must be at most 8 characters"));
        assert!(err(json!([{"position": 40, "alignOn": ",."}])).contains("`alignOn` must be one character"));
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb"})).unwrap();
        let many: Vec<Value> = (0..257).map(|i| json!({"position": i})).collect();
        let e = s.execute("text.tabs.set", &json!({ "stops": many.clone() })).unwrap_err().to_string();
        assert!(e.contains("at most 256 tab stops"), "{e}");
        // The supplied list is counted, not the stops left once those at one position merge.
        let same: Vec<Value> = (0..257).map(|_| json!({"position": 5})).collect();
        assert!(s.execute("text.tabs.set", &json!({ "stops": same })).unwrap_err().to_string().contains("at most 256 tab stops"));
        assert_eq!(s.execute("text.tabs.set", &json!({ "stops": &many[..256] })).unwrap()["stops"], json!(256));
        let ok = super::parse_stops(&json!({"stops": [{"position": 0, "leader": "12345678", "alignOn": "€"}]})).unwrap();
        assert_eq!((ok[0].leader.as_str(), ok[0].align_on), ("12345678", '€'));
    }

    /// Setting the stops the paragraphs already hold, while the Type tool is typing, still ends the
    /// typing session: the typing is its own undo step, as when the stops change.
    #[test]
    fn setting_the_same_stops_ends_the_typing() {
        use vectorcraft_tools::{PointerEvent, PointerKind};

        use crate::ViewInfo;
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let id = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb"})).unwrap()["id"].as_u64().unwrap();
        let stops = json!({"stops": [{"position": 40}], "ids": [id]});
        s.execute("text.tabs.set", &stops).unwrap();
        let v = ViewInfo::default();
        s.select_tool("type", v).unwrap();
        let b = s.doc().unwrap().doc.bounds_of(&[vectorcraft_doc::NodeId(id)], false).unwrap();
        for kind in [PointerKind::Down, PointerKind::Up] {
            s.pointer(&PointerEvent::new(kind, b.x1 - 1.0, b.center().y), v).unwrap();
        }
        s.tool_text("!", v).unwrap();
        assert!(crate::cmd::typing_in_progress(&s));
        let steps = s.active().unwrap().history.undo.len();
        s.execute("text.tabs.set", &stops).unwrap();
        assert!(!crate::cmd::typing_in_progress(&s));
        let labels: Vec<String> = s.active().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
        assert_eq!((labels.len(), labels.last().map(String::as_str)), (steps + 1, Some("Typing")));
    }
}
