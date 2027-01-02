//! Window → Type → Tabs: tab stops of the selected text objects' paragraphs.

use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind, TabAlign, TabStop, TextObject};

use super::typecmd::{TextRange, para_span, refresh_bounds, text_targets};
use super::{CommandSpec, Result, Session, bad, cmd, has_selection};
use crate::DocState;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "text.tabs.set",
            "Set Tab Stops",
            ["Window", "Tabs"],
            None,
            "{stops: [{position: pt, align?: left|center|right|decimal, leader?: \". \", alignOn?: \".\"}], ids?|id?, start?: byte, end?: byte, typeSelection?: bool = false (as text.setFormat)} replace the tab stops of the selected text (with a range: of the paragraphs it touches); at most 256 stops, or no more than each targeted paragraph already holds, positions 0..=100000 pt; supplied align, leader and alignOn must be strings, a leader has at most 8 characters and alignOn exactly one; stops are sorted by position, and of stops at one position the first given is kept",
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
    let mut fewest: Option<usize> = None;
    for id in &ids {
        if let Some(NodeKind::Text(t)) = doc.node(*id).map(|node| &node.kind) {
            let held = match para_span(range, t) {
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
    let unchanged = ids.iter().all(|id| match doc.node(*id).map(|node| &node.kind) {
        Some(NodeKind::Text(t)) => match para_span(range, t) {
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
                let span = para_span(range, t);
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
        Some(NodeKind::Text(t)) => Some(t.para_at(para_span(range, t).map_or(0, |r| r.start)).tabs.clone()),
        _ => None,
    });
    Ok(json!({ "stops": serde_json::to_value(tabs.unwrap_or_default()).unwrap_or(Value::Null) }))
}

/// How the tab stops of a watched paragraph were replaced ([`Session::watch_tab_stops`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplacedStops {
    /// The paragraph lost all its stops while its text had `among` paragraphs, and the text has had that many since.
    Cleared { among: usize },
    /// The paragraph got other stops, or it is gone.
    Other,
}

/// The tab stops of a paragraph, watched while commands run ([`Session::watch_tab_stops`]).
#[derive(Clone, Debug)]
pub struct WatchedStops {
    document: (u64, u64),
    text: NodeId,
    paragraph: usize,
    stops: Vec<TabStop>,
    /// The interaction whose preview shows the stops. They are compared once it has ended.
    shown_by: Option<u64>,
    /// The document they were last compared in. One that a command left as it was is not read again. The weak pointer
    /// keeps its address from being used for another one.
    seen: Weak<Document>,
    replaced: Option<ReplacedStops>,
}

impl WatchedStops {
    /// The `stops` that `paragraph` of `text` has in `document`, given by its [`DocState::uid`] and [`DocState::reverts`].
    pub fn new(document: (u64, u64), text: NodeId, paragraph: usize, stops: Vec<TabStop>) -> Self {
        Self { document, text, paragraph, stops, shown_by: None, seen: Weak::new(), replaced: None }
    }

    fn is_same(&self, other: &Self) -> bool {
        (self.document, self.text, self.paragraph) == (other.document, other.text, other.paragraph) && self.stops == other.stops
    }

    fn text_in<'a>(&self, doc: &'a Document) -> Option<&'a TextObject> {
        match &doc.node(self.text)?.kind {
            NodeKind::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The stops of the paragraph in `doc`. `None` when the text has no such paragraph.
    fn stops_in<'a>(&self, doc: &'a Document) -> Option<&'a [TabStop]> {
        let text = self.text_in(doc)?;
        (self.paragraph == 0 || self.paragraph < text.paragraph_count()).then(|| text.para_at(self.paragraph).tabs.as_slice())
    }

    /// Whether only the preview of the open interaction of `st` shows the stops.
    fn is_previewed(&self, st: &DocState) -> bool {
        let stops = Some(self.stops.as_slice());
        st.interaction.as_ref().is_some_and(|it| self.stops_in(&it.doc) != stops) && self.stops_in(&st.doc) == stops
    }

    /// Compares the stops with those of the paragraph in `st`. What an interaction shows does not count, because it can
    /// still be canceled. A batch (`in_batch`) holds an interaction open too, and what its steps did counts.
    fn compare(&mut self, st: &DocState, in_batch: bool) {
        let open = st.interaction.as_ref();
        if self.shown_by.is_some() && self.shown_by == open.map(|it| it.id) {
            return;
        }
        self.shown_by = None;
        let doc = open.filter(|_| !in_batch).map_or(&st.doc, |it| &it.doc);
        let now = Arc::downgrade(doc);
        if Weak::ptr_eq(&self.seen, &now) {
            return;
        }
        self.seen = now;
        // Counting the paragraphs reads the whole text, so it is done only for stops that were cleared.
        let paragraphs = || self.text_in(doc).map(TextObject::paragraph_count);
        let stops = self.stops_in(doc);
        let replaced = match self.replaced {
            Some(ReplacedStops::Cleared { among }) if paragraphs() == Some(among) => return,
            Some(ReplacedStops::Cleared { .. }) => ReplacedStops::Other,
            // Also after other stops: those made from then on are new ones.
            _ if stops.is_some_and(<[TabStop]>::is_empty) => paragraphs().map_or(ReplacedStops::Other, |among| ReplacedStops::Cleared { among }),
            None if stops == Some(self.stops.as_slice()) => return,
            _ => ReplacedStops::Other,
        };
        self.replaced = Some(replaced);
    }
}

impl Session {
    /// Watches the tab stops `given` in place of those watched before, and returns how each of them was replaced. Every
    /// command since the last call counts, such as a step of a batch, also when a later one made the same stops again.
    pub fn watch_tab_stops<const N: usize>(&mut self, given: [Option<WatchedStops>; N]) -> [Option<ReplacedStops>; N] {
        let known: Vec<WatchedStops> = self.docs.iter_mut().flat_map(|st| std::mem::take(&mut st.watched_tab_stops)).collect();
        given.map(|given| {
            let mut given = given?;
            let Some(st) = self.docs.iter_mut().find(|st| (st.uid, st.reverts) == given.document) else {
                return Some(ReplacedStops::Other);
            };
            if let Some(known) = known.iter().find(|known| known.is_same(&given)) {
                given = known.clone();
            } else if given.is_previewed(st) {
                given.shown_by = st.interaction.as_ref().map(|it| it.id);
            }
            given.compare(st, false);
            let replaced = given.replaced;
            if replaced.is_none() {
                st.watched_tab_stops.push(given);
            }
            replaced
        })
    }

    /// Compares the watched tab stops with those the documents have after a command ([`Self::watch_tab_stops`]).
    pub(crate) fn note_replaced_tab_stops(&mut self) {
        if self.previewing {
            return;
        }
        let in_batch = self.batch_stash.is_some();
        for st in self.docs.iter_mut().filter(|st| !st.watched_tab_stops.is_empty()) {
            let mut watched = std::mem::take(&mut st.watched_tab_stops);
            for stops in &mut watched {
                stops.compare(st, in_batch);
            }
            st.watched_tab_stops = watched;
        }
    }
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

    /// Watched stops count as cleared when a step of a batch clears them, also when a later step makes the same list again.
    /// What a batch does that fails or is discarded does not count, and neither does a preview that is canceled.
    #[test]
    fn watched_stops_are_replaced_by_each_step_that_stays() {
        use super::{NodeId, NodeKind, ReplacedStops, WatchedStops};

        let (clear, set) = ("text.tabs.clear", "text.tabs.set");
        for (case, replaced) in [
            ("a batch", Some(ReplacedStops::Cleared { among: 2 })),
            ("a batch that sets other stops first", Some(ReplacedStops::Cleared { among: 2 })),
            ("a batch that fails", None),
            ("a discarded batch", None),
            ("a replay of a discarded preview", None),
            ("a canceled preview", None),
            ("another list", Some(ReplacedStops::Other)),
        ] {
            let mut s = Session::new();
            s.execute("file.new", &json!({})).unwrap();
            let id = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "a\tb\nc"})).unwrap()["id"].as_u64().unwrap();
            let stops = json!({"ids": [id], "stops": [{"position": 40}]});
            s.execute(set, &stops).unwrap();
            let before = {
                let st = s.active().unwrap();
                let NodeKind::Text(text) = &st.doc.node(NodeId(id)).unwrap().kind else { panic!("no text") };
                WatchedStops::new((st.uid, st.reverts), NodeId(id), 1, text.para_at(1).tabs.clone())
            };
            assert_eq!(s.watch_tab_stops([Some(before.clone())]), [None], "{case}");
            let mut commands = vec![json!({"command": clear, "params": {"ids": [id]}}), json!({"command": set, "params": stops})];
            match case {
                "a canceled preview" => {
                    s.begin_interaction("Tabs").unwrap();
                    s.preview(clear, &json!({"ids": [id]})).unwrap();
                    s.cancel_interaction().unwrap();
                }
                "another list" => {
                    s.execute(set, &json!({"ids": [id], "stops": [{"position": 50}]})).unwrap();
                }
                _ => {
                    if case == "a batch that sets other stops first" {
                        commands.insert(0, json!({"command": set, "params": {"ids": [id], "stops": [{"position": 50}]}}));
                    }
                    if case == "a batch that fails" {
                        commands.push(json!({"command": set, "params": {"ids": [id], "stops": [{"position": 200000}]}}));
                    }
                    let mut batch = json!({"commands": commands, "discard": case == "a discarded batch"});
                    let ran = if case == "a replay of a discarded preview" {
                        batch["discardedPreview"] = json!(true);
                        s.replay("command.batch", &batch)
                    } else {
                        s.execute("command.batch", &batch)
                    };
                    assert_eq!(ran.is_ok(), case != "a batch that fails", "{case}");
                }
            }
            assert_eq!(s.watch_tab_stops([Some(before)]), [replaced], "{case}");
        }
    }
}
