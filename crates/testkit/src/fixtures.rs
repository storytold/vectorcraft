//! Sessions and documents in known states.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};
use vectorcraft_engine::{ProcessInputs, Session};
pub use vectorcraft_testkit_core::fixtures::*;

/// Execute a command and panic with context on error.
#[track_caller]
pub fn exec(s: &mut Session, id: &str, params: Value) -> Value {
    match s.execute(id, &params) {
        Ok(v) => v,
        Err(e) => panic!("`{id}` {params} failed: {e}"),
    }
}

/// The `id` field of a creation command's result.
#[track_caller]
pub fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}")))
}

/// The created date (Unix seconds) of every fixture document: File Info dates come from the clock
/// otherwise, and documents made a second apart would not compare equal.
pub const CREATED: i64 = 1_767_225_600;

/// A session with one new `w`×`h` document, dated [`CREATED`].
pub fn session_with(w: f64, h: f64) -> Session {
    let mut s = Session::new();
    exec(&mut s, "file.new", json!({"width": w, "height": h, "created": CREATED}));
    s
}

/// A session with one new 400×300 document.
pub fn session() -> Session {
    session_with(400.0, 300.0)
}

pub fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&exec(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})))
}
pub fn ellipse(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&exec(s, "shape.ellipse", json!({"x": x, "y": y, "width": w, "height": h})))
}
pub fn star(s: &mut Session, cx: f64, cy: f64, r1: f64, r2: f64) -> NodeId {
    id_of(&exec(s, "shape.star", json!({"cx": cx, "cy": cy, "radius1": r1, "radius2": r2, "points": 5})))
}
pub fn select(s: &mut Session, ids: &[NodeId]) {
    exec(s, "select.set", json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}));
}

/// Place `png` as `cut.png` with `params` (`file.place`'s, besides `name` and `dataBase64`), then
/// cut the placed image's pixel data short right after its first `IDAT` chunk's type, as a
/// document saved with a damaged image holds it: the header still reads, but the renderer can't
/// decode the image and draws nothing. Place refuses such a file, so tests cut a placed one. The
/// image is stored under the key of its new bytes. → `file.place`'s reply.
pub fn place_cut_png(s: &mut Session, png: &[u8], params: Value) -> Value {
    let mut p = json!({"name": "cut.png", "dataBase64": vectorcraft_format::base64_encode(png)});
    if let (Some(o), Value::Object(extra)) = (p.as_object_mut(), params) {
        o.extend(extra);
    }
    let r = exec(s, "file.place", p);
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let old = im.key.clone();
    let mut bytes = doc.images[&old].bytes.to_vec();
    let idat = bytes.windows(4).position(|w| w == b"IDAT").unwrap();
    bytes.truncate(idat + 8);
    let cut = vectorcraft_doc::ImageBlob::new("image/png", bytes);
    let key = cut.content_key();
    doc.images.insert(key.clone(), cut);
    if let Some(Node { kind: NodeKind::Image(im), .. }) = doc.node_mut(id) {
        im.key = key;
    }
    let mut shown = false;
    doc.visit_images(|_, im| shown |= im.key == old);
    if !shown {
        doc.images.remove(&old);
    }
    r
}

/// The three standard fixture states for sweeping commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixture {
    /// A new document with nothing in it.
    Empty,
    /// One rectangle, selected.
    Single,
    /// Several overlapping objects of different kinds (paths, live shapes, text, a group), three selected.
    Multi,
}

impl Fixture {
    pub const ALL: [Fixture; 3] = [Fixture::Empty, Fixture::Single, Fixture::Multi];

    pub fn session(self) -> Session {
        let mut s = session();
        match self {
            Fixture::Empty => {}
            Fixture::Single => {
                rect(&mut s, 50.0, 50.0, 100.0, 60.0);
            }
            Fixture::Multi => {
                let a = rect(&mut s, 40.0, 40.0, 120.0, 80.0);
                let b = ellipse(&mut s, 100.0, 60.0, 90.0, 90.0);
                let c = star(&mut s, 200.0, 150.0, 50.0, 25.0);
                let t = id_of(&exec(&mut s, "text.create", json!({"x": 20, "y": 250, "text": "Hi", "size": 24})));
                let p = id_of(&exec(
                    &mut s,
                    "path.create",
                    json!({"anchors": [{"x": 250, "y": 30}, {"x": 330, "y": 60, "in": [300, 20], "out": [360, 100]}, {"x": 300, "y": 140}], "closed": false}),
                ));
                let g1 = rect(&mut s, 300.0, 200.0, 40.0, 40.0);
                let g2 = ellipse(&mut s, 320.0, 220.0, 40.0, 40.0);
                select(&mut s, &[g1, g2]);
                exec(&mut s, "object.group", json!({}));
                let _ = (t, p);
                select(&mut s, &[a, b, c]);
            }
        }
        s
    }
}

/// The start of many calls: it builds a [`Fixture`]'s session once and gives each call a fork of it
/// ([`Session::fork`]), so no call sees what another one changed in its session. When a call changed
/// something that documents of the whole process depend on, such as the fonts
/// ([`ProcessInputs`]), the next call gets a session built again.
pub struct FixtureStart {
    fixture: Fixture,
    built: Option<(ProcessInputs, Session)>,
    builds: usize,
}

/// The document that a call starts with ([`FixtureStart::document`]).
pub struct StartDocument {
    /// The one of the call's session.
    pub(crate) own: Arc<Document>,
    /// The one of the fixture's session, which `own` is a copy of.
    pub(crate) fixture: Arc<Document>,
}

impl FixtureStart {
    pub fn new(fixture: Fixture) -> Self {
        Self { fixture, built: None, builds: 0 }
    }

    /// A session in the fixture's state.
    #[track_caller]
    pub fn session(&mut self) -> Session {
        self.session_at(ProcessInputs::now())
    }

    #[track_caller]
    pub(crate) fn session_at(&mut self, now: ProcessInputs) -> Session {
        let fixture = self.fixture;
        let built = match self.built.take() {
            Some((inputs, s)) if inputs == now => s,
            _ => {
                self.builds += 1;
                fixture.session()
            }
        };
        let fork = built.fork().unwrap_or_else(|| panic!("the {fixture:?} session has no fork"));
        self.built = Some((now, built));
        fork
    }

    /// The document that the call in `s`, the session given last, starts with. A call that edits
    /// nothing leaves it in place.
    pub fn document(&self, s: &Session) -> Option<StartDocument> {
        let fixture = self.built.as_ref()?.1.active()?.doc.clone();
        Some(StartDocument { own: s.active()?.doc.clone(), fixture })
    }

    /// How many times the fixture's session was built.
    pub fn builds(&self) -> usize {
        self.builds
    }
}

/// A document touching most node kinds and appearance features, built through commands (so its
/// history is non-trivial). Selection is left empty.
pub fn rich_session() -> Session {
    let mut s = session_with(500.0, 400.0);
    let a = rect(&mut s, 20.0, 20.0, 150.0, 100.0);
    exec(
        &mut s,
        "paint.setFill",
        json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}], "angle": 30}}),
    );
    let b = ellipse(&mut s, 100.0, 60.0, 120.0, 120.0);
    exec(&mut s, "transparency.set", json!({"opacity": 60, "blend": "Multiply"}));
    exec(&mut s, "stroke.set", json!({"weight": 4, "dash": [6, 3], "cap": "round"}));
    let c = star(&mut s, 300.0, 100.0, 60.0, 30.0);
    exec(&mut s, "effect.apply", json!({"effect": "distort.roughen", "params": {"size": 3, "detail": 5, "seed": 7}}));
    let l = id_of(&exec(&mut s, "shape.line", json!({"x1": 20, "y1": 300, "x2": 200, "y2": 350})));
    exec(&mut s, "stroke.set", json!({"weight": 3, "endArrow": "Arrow"}));
    let tx = id_of(&exec(&mut s, "text.create", json!({"x": 250, "y": 300, "text": "VectorCraft", "size": 30})));
    // A non-default paragraph composer, so format round trips cover it.
    exec(&mut s, "text.setFormat", json!({"ids": [tx.0], "composer": "singleLine"}));
    // Area type with non-default Area Type Options (vertical alignment, inset).
    let area = id_of(&exec(
        &mut s,
        "text.create",
        json!({"x": 250, "y": 340, "text": "Centred area type", "size": 12, "area": {"width": 120, "height": 50}}),
    ));
    select(&mut s, &[area]);
    exec(&mut s, "text.areaOptions", json!({"verticalAlign": "center", "inset": 2}));
    let _ = id_of(&exec(
        &mut s,
        "text.create",
        json!({"x": 300, "y": 330, "size": 14, "text": "Area type shrinks its text to fit the frame.",
               "area": {"width": 150, "height": 40, "fit": "shrinkText", "fitMinPercent": 40}}),
    ));
    // Area type whose paragraphs differ (alignment, spacing, tabs).
    let para = id_of(&exec(
        &mut s,
        "text.create",
        json!({"x": 20, "y": 360, "text": "Heading\nBody one\tx\nBody two", "size": 9, "area": {"width": 160, "height": 36}}),
    ));
    exec(&mut s, "text.setStyle", json!({"id": para, "justify": "center", "start": 0, "end": 0}));
    exec(&mut s, "text.setFormat", json!({"ids": [para], "spaceBefore": 3, "firstLineIndent": 6, "start": 9, "end": 9}));
    exec(&mut s, "text.tabs.set", json!({"ids": [para], "stops": [{"position": 80, "align": "right"}], "start": 9, "end": 9}));
    exec(&mut s, "layer.new", json!({"name": "Top"}));
    let d = rect(&mut s, 350.0, 200.0, 80.0, 80.0);
    let e = ellipse(&mut s, 380.0, 230.0, 80.0, 80.0);
    select(&mut s, &[d, e]);
    exec(&mut s, "object.compoundPath.make", json!({}));
    let clip = ellipse(&mut s, 30.0, 150.0, 80.0, 80.0);
    let inner = rect(&mut s, 10.0, 170.0, 140.0, 30.0);
    exec(&mut s, "paint.setFill", json!({"color": "#22aa44"}));
    select(&mut s, &[inner, clip]);
    exec(&mut s, "object.clippingMask.make", json!({}));
    // Type with an inline graphic: a symbol (a small circle, drawn here) set in a line of text.
    let dot = ellipse(&mut s, 440.0, 40.0, 12.0, 12.0);
    select(&mut s, &[dot]);
    exec(&mut s, "symbol.new", json!({"name": "Dot"}));
    let t = id_of(&exec(&mut s, "text.create", json!({"x": 250, "y": 370, "text": "Tap  to add", "size": 18})));
    exec(&mut s, "text.insertInline", json!({"id": t.0, "at": 4, "symbol": "Dot"}));
    // Variables (data merge): both kinds, bound to art, with two dataset rows and one applied,
    // so format round trips cover the definitions, the bindings and the rows.
    exec(&mut s, "variable.define", json!({"name": "Title", "kind": "text"}));
    exec(&mut s, "variable.define", json!({"name": "Badge", "kind": "visibility"}));
    exec(&mut s, "variable.bind", json!({"variable": "Title", "ids": [tx.0]}));
    exec(&mut s, "variable.bind", json!({"variable": "Badge", "ids": [a]}));
    exec(&mut s, "dataset.new", json!({"name": "Row 1", "values": {"Title": "Merged", "Badge": true}}));
    exec(&mut s, "dataset.new", json!({"name": "Row 2", "values": {"Title": "Other"}}));
    exec(&mut s, "dataset.select", json!({"name": "Row 1"}));
    let _ = (a, b, c, l);
    exec(&mut s, "select.none", json!({}));
    s
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::stroke_geometry::{trims_inner_lobes, with_trim_inner_lobes};

    use super::*;
    use crate::invariants::doc_json;

    /// What a person or a command sees of a session: its choices, its journal, and each document with
    /// its selection and every undo and redo step. Without the documents' uids, which no two
    /// documents share: the paints name the document in front by its uid, which reads `own` here.
    fn state(s: &Session) -> Value {
        let paint = format!("{:?}", s.paint).replace(&format!("front: Some({})", uid(s)), "front: own");
        let steps = |steps: &[vectorcraft_engine::HistoryEntry]| -> Vec<Value> {
            steps.iter().map(|e| json!([e.label, doc_json(&e.doc), format!("{:?}", e.selection)])).collect()
        };
        let documents: Vec<Value> = s
            .documents()
            .iter()
            .map(|d| {
                json!({
                    "title": d.title(),
                    "document": doc_json(&d.doc),
                    "dirty": d.is_dirty(),
                    "selection": format!("{:?}", d.selection),
                    "layer": format!("{:?}", d.active_layer),
                    "revision": d.revision,
                    "undo": steps(&d.history.undo),
                    "redo": steps(&d.history.redo),
                    "limit": d.history.limit,
                })
            })
            .collect();
        json!({
            "documents": documents,
            "active": s.active_index(),
            "activations": s.activations(),
            "untitled": s.peek_untitled(),
            "tool": s.tool_id(),
            "paint": format!("{paint} {} {:?} {:?}", s.fill_active, s.last_solid, s.last_gradient),
            "recent": format!("{:?}", s.recent_colors),
            "drawMode": format!("{:?} {:?}", s.draw_mode, s.draw_inside),
            "prefs": serde_json::to_value(&s.prefs).unwrap(),
            "journal": s.journal.iter().collect::<Vec<_>>(),
        })
    }

    fn uid(s: &Session) -> u64 {
        s.active().unwrap().uid
    }

    /// A fork of each fixture is as a session built by the commands is, and the same commands that go
    /// on from the history, the clipboard, the paints and the document count give the same in both.
    #[test]
    fn a_fork_equals_a_newly_built_session() {
        for fx in Fixture::ALL {
            let (mut built, mut fork) = (fx.session(), FixtureStart::new(fx).session());
            assert_eq!(state(&fork), state(&built), "{fx:?}");
            for (id, params) in [
                ("edit.undo", json!({})),
                ("edit.redo", json!({})),
                ("edit.copy", json!({})),
                ("edit.paste", json!({})),
                ("paint.setFill", json!({"color": "#22aa44"})),
                ("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})),
                ("file.new", json!({"width": 50, "height": 50, "created": CREATED})),
            ] {
                let run = |s: &mut Session| s.execute(id, &params).map_err(|e| e.to_string());
                assert_eq!(run(&mut fork), run(&mut built), "{fx:?}: {id}");
                assert_eq!(state(&fork), state(&built), "{fx:?}: after {id}");
            }
        }
    }

    /// What one call changes in its session is seen neither in a session given before it nor in one
    /// given after it, and no two of the sessions have a document with the same uid.
    #[test]
    fn a_change_in_one_fork_is_not_seen_in_another() {
        let mut start = FixtureStart::new(Fixture::Multi);
        let (mut changed, before) = (start.session(), start.session());
        let expected = state(&before);
        exec(&mut changed, "paint.setFill", json!({"color": "#22aa44"}));
        exec(&mut changed, "prefs.set", json!({"key": "historyStates", "value": 60}));
        exec(&mut changed, "edit.undo", json!({}));
        exec(&mut changed, "edit.undo", json!({}));
        exec(&mut changed, "select.none", json!({}));
        rect(&mut changed, 1.0, 2.0, 3.0, 4.0);
        open_second(&mut changed);
        let after = start.session();
        assert_ne!(state(&changed), expected);
        assert_eq!(state(&before), expected);
        assert_eq!(state(&after), expected);
        let uids: std::collections::HashSet<u64> = [&changed, &before, &after].iter().flat_map(|s| s.documents()).map(|d| d.uid).collect();
        assert_eq!(uids.len(), 4, "{uids:?}");
    }

    /// A new artboard gets the id that it gets in a newly built session, whatever other sessions added,
    /// also after the undo of a step of the fixture.
    #[test]
    fn artboards_get_the_ids_of_a_newly_built_session() {
        let id = add_artboard(&mut Fixture::Multi.session());
        let mut start = FixtureStart::new(Fixture::Multi);
        let mut given: Vec<Session> = (0..4).map(|_| start.session()).collect();
        for (at, s) in given.iter_mut().enumerate() {
            if at % 2 == 1 {
                exec(s, "edit.undo", json!({}));
            }
            assert_eq!(add_artboard(s), id, "session {at}");
        }
        assert_eq!(add_artboard(&mut start.session()), id, "a session given after the others");
    }

    /// A fork gives its artboards the ids that the session it was made from gives them, and none twice:
    /// after the undo of its own step and of one from before the fork, and in a new document made from
    /// such a step.
    #[test]
    fn a_fork_counts_artboards_as_a_session_without_one() {
        let added = |s: &mut Session| {
            let first = add_artboard(s);
            for _ in 0..2 {
                exec(s, "edit.undo", json!({}));
            }
            let second = add_artboard(s);
            exec(s, "edit.newDocumentFromState", json!({"index": 0}));
            [first, second, add_artboard(s)]
        };
        let mut s = session_with(100.0, 100.0);
        rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let ids = added(&mut s.fork().unwrap());
        assert!(ids[0] < ids[1] && ids[1] < ids[2], "{ids:?}");
        assert_eq!(added(&mut s), ids);
    }

    /// The bookmarks on the states of a session are on the same states of its fork, before the fork has
    /// run a command and after it has undone a step.
    #[test]
    fn a_fork_keeps_the_bookmarks_on_its_states() {
        let mut s = session_with(100.0, 100.0);
        rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        exec(&mut s, "history.addBookmark", json!({"name": "Square"}));
        exec(&mut s, "history.addBookmark", json!({"name": "Empty", "index": 0}));
        let mut fork = s.fork().unwrap();
        let bookmarked = |s: &Session| {
            let st = s.doc().unwrap();
            st.history.bookmark_at(&st.doc, st.history.undo.len()).map(|b| b.name.clone())
        };
        assert_eq!(bookmarked(&fork).as_deref(), Some("Square"));
        exec(&mut fork, "edit.undo", json!({}));
        assert_eq!(bookmarked(&fork).as_deref(), Some("Empty"));
    }

    /// New art on a locked artboard can be edited while it stays selected. Deselecting it in one
    /// session leaves it so in the others.
    #[test]
    fn new_art_on_a_locked_artboard_is_kept_by_each_session() {
        let mut s = session_with(100.0, 100.0);
        exec(&mut s, "artboard.setProps", json!({"index": 0, "locked": true}));
        rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let (mut deselected, other) = (s.fork().unwrap(), s.fork().unwrap());
        exec(&mut deselected, "select.none", json!({}));
        assert_eq!([&deselected, &other, &s].map(|s| s.doc().unwrap().doc.new_art.get().len()), [0, 1, 1]);
    }

    /// The id of an artboard added in `s`.
    fn add_artboard(s: &mut Session) -> u32 {
        exec(s, "artboard.new", json!({"x": 900, "y": 0, "width": 50, "height": 50}));
        s.doc().unwrap().doc.artboards.last().unwrap().id
    }

    /// Opens a second document in `s`.
    fn open_second(s: &mut Session) {
        exec(s, "file.new", json!({"width": 50, "height": 50, "created": CREATED}));
    }

    /// The journal of a fork names the fork's documents: taking back its last entry takes the step
    /// out of its own Action Studio list, and the list of the session it was made from stays.
    #[test]
    fn a_fork_takes_back_its_own_recorded_step() {
        let recorded = |s: &Session| s.active().unwrap().action_studio.entry_count();
        let mut s = session();
        open_second(&mut s);
        Arc::make_mut(&mut s.doc_mut().unwrap().action_studio).recording_paused = false;
        rect(&mut s, 10.0, 10.0, 20.0, 20.0);
        let mut fork = s.fork().unwrap();
        assert_eq!([recorded(&s), recorded(&fork)], [1, 1]);
        assert_ne!(uid(&s), uid(&fork));
        let taken = fork.take_back_journaled(0, "shape.rectangle").unwrap();
        assert_eq!(taken["width"], json!(20.0));
        assert_eq!([recorded(&s), recorded(&fork)], [1, 0]);
    }

    /// A session in the middle of something has no fork, and has one again when that has ended.
    #[test]
    fn a_session_in_the_middle_of_an_edit_has_no_fork() {
        let mut s = Fixture::Single.session();
        s.begin_interaction("Drag").unwrap();
        assert!(s.fork().is_none(), "an interaction is open");
        s.cancel_interaction().unwrap();
        assert!(s.fork().is_some(), "the interaction has ended");
        exec(&mut s, "edit.undoGroup.begin", json!({}));
        assert!(s.fork().is_none(), "an undo group is open");
        exec(&mut s, "edit.undoGroup.end", json!({}));
        assert!(s.fork().is_some(), "the undo group has ended");
        s.doc_mut().unwrap().path = Some("art.vectorcraft".into());
        assert!(s.fork().is_none(), "the document has a file");
    }

    /// The paints of a fork name the fork's documents: new art is linked to the graphic style chosen
    /// for it, and Redo gives the fill its pattern back, as in the session it was made from.
    #[test]
    fn the_paints_of_a_fork_name_its_own_documents() {
        let mut s = Fixture::Single.session();
        exec(&mut s, "graphicStyle.new", json!({"name": "Plain"}));
        exec(&mut s, "select.none", json!({}));
        exec(&mut s, "graphicStyle.apply", json!({"name": "Plain"}));
        assert_eq!(s.new_art_transparency().2, Some("Plain"));
        assert_eq!(s.fork().unwrap().new_art_transparency().2, Some("Plain"));

        let mut s = session();
        exec(&mut s, "pattern.new", json!({"name": "Dots"}));
        exec(&mut s, "paint.setFill", json!({"pattern": "Dots"}));
        let dots = s.paint.fill.clone();
        exec(&mut s, "edit.undo", json!({}));
        assert_ne!(s.paint.fill, dots, "Undo took the pattern away");
        let mut fork = s.fork().unwrap();
        for s in [&mut s, &mut fork] {
            exec(s, "edit.redo", json!({}));
            assert_eq!(s.paint.fill, dots);
        }
    }

    /// An action that records art and an undo step that keeps a selected gradient stop or Appearance
    /// row name the document, so the session has no fork, also once the stop or row is not selected.
    #[test]
    fn a_session_whose_steps_name_a_document_has_no_fork() {
        let mut s = session();
        s.journal.hold(Some(0));
        rect(&mut s, 1.0, 2.0, 3.0, 4.0);
        s.journal.hold(None);
        assert!(s.fork().is_none(), "the journal holds recorded art");

        for (select, params) in [("gradient.selectStop", json!({"index": 1})), ("appearance.setActiveItem", json!({"index": 0}))] {
            let mut s = Fixture::Single.session();
            exec(&mut s, "paint.setFill", json!({"gradient": {"kind": "linear"}}));
            assert!(s.fork().is_some(), "before {select}");
            exec(&mut s, select, params);
            exec(&mut s, "transparency.set", json!({"opacity": 60}));
            exec(&mut s, select, json!({"index": null}));
            assert!(s.fork().is_none(), "a step after {select}");
        }
    }

    /// The fixture is built for the first call, and again only when something outside the documents
    /// that they depend on has changed.
    #[test]
    fn the_start_session_is_built_again_only_when_the_process_changed() {
        let mut start = FixtureStart::new(Fixture::Single);
        assert!(start.document(&Session::new()).is_none());
        let first = ProcessInputs::now();
        let second = with_trim_inner_lobes(!trims_inner_lobes(), ProcessInputs::now);
        assert_ne!(second, first);
        let mut documents = vec![];
        for (inputs, builds) in [(&first, 1), (&first, 1), (&second, 2), (&second, 2)] {
            let s = start.session_at(inputs.clone());
            assert_eq!(start.builds(), builds);
            documents.push(start.document(&s).unwrap());
        }
        let fixtures: Vec<bool> = documents.windows(2).map(|pair| Arc::ptr_eq(&pair[0].fixture, &pair[1].fixture)).collect();
        assert_eq!(fixtures, [true, false, true]);
        assert!(documents.windows(2).all(|pair| !Arc::ptr_eq(&pair[0].own, &pair[1].own)));
    }
}
