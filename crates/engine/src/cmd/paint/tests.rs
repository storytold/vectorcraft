//! The Fill/Stroke proxies' "?" ([`DocState::proxy_mixed`]) finds the selected objects through the
//! id cache: it answers as a walk of the whole document does, and with a few objects selected it
//! reads only those. The two edits of `transparency.set` are one undo step, or none when one fails.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeId, NodeKind, Selection};

use super::{live_paint_covered, painted, picked_paints, proxy_paint, same_in_proxy};
use crate::{DocState, EngineError, Session};

thread_local! {
    /// [`gathered`] of this thread.
    static GATHERED: Cell<u64> = const { Cell::new(0) };
}

/// Adds one to [`gathered`]: `proxy_mixed_with` read a node while looking for the selected ones.
pub(super) fn note_gathered() {
    GATHERED.set(GATHERED.get() + 1);
}

/// How many nodes `proxy_mixed_with` has read on this thread while looking for the selected ones.
fn gathered() -> u64 {
    GATHERED.get()
}

/// Compare the proxy paints by finding the selected objects in a walk of the whole document.
fn walked(st: &DocState, item: Option<usize>, points: &[(NodeId, Vec<usize>)]) -> (bool, bool) {
    if st.selection.is_empty() {
        return (false, false);
    }
    if st.selection.symbol_part.is_some() {
        return (false, false);
    }
    let ids: HashSet<NodeId> = st.selection.objects.iter().copied().collect();
    let mut selected = vec![];
    let covered = live_paint_covered(&st.doc, &st.selection.objects);
    st.doc.walk(|n| {
        if ids.contains(&n.id) {
            selected.push(n);
        }
    });
    let owner = |n| super::super::appearance::selected_appearance_owner(st, n);
    let mut subjects = item.into_iter().flat_map(|_| st.appearance_selection());
    let first = subjects.next();
    let owners: HashSet<_> = first.into_iter().chain(subjects).map(|n| n.id).collect();
    let differ = |stroke: bool| {
        let active = first.and_then(|f| f.appearance.item_of_kind(item, !stroke).map(|index| (&*f.appearance, index)));
        let subjects = if active.is_some() && st.selection.target.is_some() { first.as_slice() } else { &selected };
        let mut seen = HashSet::new();
        let mut paints = subjects.iter().flat_map(|&n| {
            if let Some((first, index)) = active {
                let subject = owner(n);
                if !owners.contains(&subject.id) || !seen.insert(std::ptr::from_ref(subject)) {
                    return vec![];
                }
                if subject.appearance.items.iter().any(|row| row.is_fill() != stroke) {
                    let row = super::aligned_row(first, &subject.appearance, index);
                    return vec![proxy_paint(subject, stroke, Some(row))];
                }
            } else if covered.contains(&n.id) {
                return vec![];
            }
            let mut contents = vec![];
            painted(super::appearance_owner(&st.doc, n), true, stroke, &mut contents);
            contents
                .into_iter()
                .flat_map(|child| match picked_paints(child, if stroke { &[] } else { points }) {
                    c if c.is_empty() => vec![proxy_paint(child, stroke, None)],
                    c => c,
                })
                .collect()
        });
        let Some(p0) = paints.next() else { return false };
        paints.any(|p| !same_in_proxy(&p0, &p))
    };
    (differ(false), differ(true))
}

/// `proxy_mixed_with` answers as [`walked`] does for `st`'s selection, for every Appearance item
/// and with and without `points`, with the id cache built and without it.
fn agree(st: &DocState, points: &[(NodeId, Vec<usize>)], what: &str) {
    for cold in [true, false] {
        if cold {
            st.doc.drop_lookup_cache();
        }
        for item in [None, Some(0), Some(1), Some(2), Some(3)] {
            for points in [points, &[]] {
                assert_eq!(
                    st.proxy_mixed_with(item, points),
                    walked(st, item, points),
                    "{what}: item {item:?}, {} picked points, cold cache {cold}",
                    points.len()
                );
            }
        }
    }
}

fn id_of(v: &serde_json::Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, fill: &str, stroke: &str) -> NodeId {
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 20, "height": 20})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": fill})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": stroke})).unwrap();
    id
}

/// Every case of [`DocState::proxy_mixed`]'s rule, each answered as a walk answers it: one object,
/// different fills or strokes, a group with different contents, a group with one of its objects,
/// objects on two layers, a hidden object, an object with two fills under an Appearance item, a
/// gradient mesh with points picked beside another object, ids not in the document and an id that
/// appears twice (a damaged file) with different paints.
#[test]
fn the_question_marks_match_a_walk_of_the_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let a = rect(&mut s, 10.0, "#ff0000", "#000000");
    let b = rect(&mut s, 40.0, "#0000ff", "#000000");
    let c = rect(&mut s, 70.0, "#ff0000", "#00ff00");
    // Two fills: [Fill, Stroke, Fill].
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 2, "color": "#0000ff"})).unwrap();
    let e = rect(&mut s, 100.0, "#ff0000", "#000000");
    let f = rect(&mut s, 130.0, "#00ff00", "#000000");
    let g = id_of(&s.execute("object.group", &json!({"ids": [e.0, f.0]})).unwrap());
    let mesh = rect(&mut s, 160.0, "#ff0000", "#000000");
    s.execute("object.mesh.create", &json!({"ids": [mesh.0], "rows": 2, "cols": 2})).unwrap();
    let hidden = rect(&mut s, 190.0, "#0000ff", "#000000");
    s.execute("object.hide", &json!({"ids": [hidden.0]})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    let h = rect(&mut s, 220.0, "#ff0000", "#000000");
    let missing = NodeId(999_999);
    let Some(NodeKind::Mesh(m)) = s.doc().unwrap().doc.node(mesh).map(|n| &n.kind) else { panic!("a gradient mesh") };
    let (p00, p01, p11) = (m.idx(0, 0), m.idx(0, 1), m.idx(1, 1));
    s.execute("object.mesh.setPointColor", &json!({"id": mesh.0, "index": p00, "color": "#00ff00"})).unwrap();
    let points = vec![(mesh, vec![p00, p01])];
    let points_alike = vec![(mesh, vec![p01, p11])];

    let selections = [
        vec![a],
        vec![a, b],
        vec![b, a],
        vec![a, h],
        vec![g],
        vec![g, e],
        vec![e, g],
        vec![f, e],
        vec![c],
        vec![c, a],
        vec![a, c],
        vec![mesh],
        vec![mesh, a],
        vec![a, mesh, h],
        vec![hidden],
        vec![hidden, b],
        vec![missing],
        vec![missing, a],
        vec![a, missing, b],
        vec![a, a],
    ];
    let check = |s: &mut Session, what: &str| {
        for sel in &selections {
            let st = s.active_mut().unwrap();
            st.selection.objects = sel.clone();
            let st = s.active().unwrap();
            agree(st, &points, &format!("{what}: {sel:?}"));
            agree(st, &points_alike, &format!("{what}: {sel:?}, alike points"));
        }
        s.execute("select.all", &json!({})).unwrap();
        agree(s.active().unwrap(), &points, &format!("{what}: Select All"));
    };
    // The child and group have different Fill colors at the same index. The group's active row
    // belongs to the only effective Appearance target when both are selected.
    s.execute("appearance.addFill", &json!({"id": g.0})).unwrap();
    s.execute("appearance.setItem", &json!({"id": g.0, "index": 0, "color": "#0000ff"})).unwrap();
    let st = s.active_mut().unwrap();
    st.selection.objects = vec![e, g];
    assert!(!st.proxy_mixed_with(Some(0), &[]).0, "the covered child's color does not make the group's active Fill mixed");

    check(&mut s, "unique ids");

    // A second node with a's id and another fill, at the end of the tree.
    let st = s.active_mut().unwrap();
    let mut copy = st.doc.node(a).unwrap().clone();
    copy.appearance.set_fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    let doc = Arc::make_mut(&mut st.doc);
    let last = doc.layers.len() - 1;
    Arc::make_mut(&mut doc.layers[last]).children_mut().unwrap().push(Arc::new(copy));
    doc.drop_lookup_cache();
    check(&mut s, "a repeated id");
    let st = s.active_mut().unwrap();
    st.selection.objects = vec![a];
    assert_eq!(st.proxy_mixed_with(None, &[]), (true, false), "the two places of a's id differ in fill");
    assert_eq!(st.proxy_mixed_with(Some(0), &[]), (true, false), "the two places of a's id differ on the active Fill");
}

/// A document of `layers` layers, each with `groups` groups of `per_group` rectangles; every other
/// rectangle red, the rest blue. Returns it with the rectangles' ids, in tree order.
fn big(layers: usize, groups: usize, per_group: usize) -> (Document, Vec<NodeId>) {
    let mut d = Document::new(612.0, 792.0);
    d.layers.clear();
    let mut rects = vec![];
    for l in 0..layers {
        let mut layer = Node::layer(d.alloc_id(), &format!("L{l}"), LayerColor::Preset(0));
        for _ in 0..groups {
            let children = (0..per_group)
                .map(|_| {
                    let id = d.alloc_id();
                    let mut ap = Appearance::default_art();
                    let red = rects.len() % 2 == 0;
                    ap.set_fill(Paint::solid(if red { Color::rgb(1.0, 0.0, 0.0) } else { Color::rgb(0.0, 0.0, 1.0) }));
                    rects.push(id);
                    Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), ap))
                })
                .collect();
            let group = Node::group(d.alloc_id(), children);
            layer.children_mut().unwrap().push(Arc::new(group));
        }
        d.layers.push(Arc::new(layer));
    }
    (d, rects)
}

fn state(doc: Document) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 612, "height": 792})).unwrap();
    s.active_mut().unwrap().doc = Arc::new(doc);
    s
}

/// With one object selected, the "?" reads only that object, not every node of the document, and
/// does not walk the tree once the id cache is built; with every object selected it walks the tree
/// once.
#[test]
fn the_question_marks_read_only_the_selected_objects() {
    let (doc, rects) = big(2, 40, 25);
    let mut s = state(doc);
    let st = s.active_mut().unwrap();
    st.selection.objects = vec![rects[777]];
    assert_eq!(st.proxy_mixed(None), (false, false));
    let (read, walks) = (gathered(), vectorcraft_doc::tree_walks());
    assert_eq!(st.proxy_mixed(None), (false, false));
    assert_eq!(gathered() - read, 1, "only the selected object is read");
    assert_eq!(vectorcraft_doc::tree_walks() - walks, 0, "the cached path answers");

    st.selection.objects = vec![rects[3], rects[1500]];
    let (read, walks) = (gathered(), vectorcraft_doc::tree_walks());
    assert_eq!(st.proxy_mixed(None), (true, false));
    assert_eq!((gathered() - read, vectorcraft_doc::tree_walks() - walks), (2, 0));

    st.selection.objects = rects.clone();
    let (read, walks) = (gathered(), vectorcraft_doc::tree_walks());
    assert_eq!(st.proxy_mixed(None), (true, false));
    assert_eq!(gathered() - read, rects.len() as u64);
    assert!(vectorcraft_doc::tree_walks() - walks <= 1, "one walk for a large selection");
}

/// How many times this thread read the groups around selected objects for their Live Paint faces
/// and edges ([`DocState::live_paint_covered_kept`]).
fn cover_reads() -> usize {
    crate::doc_state::LIVE_PAINT_COVER_READS.with(Cell::get)
}

/// After an edit the selection keeps no record of what it holds, and the proxies, the Stroke panel
/// and the "?" ask on every frame whether its objects lie in a Live Paint group. They read the
/// objects' groups once for each version of the document and selection, not once for each question.
/// A Live Paint group selected with one of its faces still counts the face with its group.
#[test]
fn live_paint_faces_are_looked_for_once_per_document_version() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let ids: Vec<NodeId> = (0..20).map(|i| rect(&mut s, 10.0 + 30.0 * f64::from(i), "#ff0000", "#000000")).collect();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    assert!(s.active().unwrap().selection_paints().is_none(), "the edit leaves the selection without a record");
    let ask = |s: &Session| {
        for _ in 0..3 {
            s.proxy_paints();
            s.shown_stroke();
            s.proxy_mixed();
            s.active().unwrap().stroke_mixed();
        }
    };
    let before = cover_reads();
    ask(&s);
    assert_eq!(cover_reads() - before, 1, "one read for this version of the document");
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let before = cover_reads();
    ask(&s);
    assert_eq!(cover_reads() - before, 1, "an edit reads them again, once");
    s.execute("select.set", &json!({"ids": [ids[0].0, ids[1].0]})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let before = cover_reads();
    ask(&s);
    assert_eq!(cover_reads() - before, 1, "another selection reads them again, once");

    // A Live Paint group with one of its edges selected too: the edge counts with its group on every ask.
    s.execute("livePaint.make", &json!({"ids": [ids[2].0, ids[3].0]})).unwrap();
    let group = s.active().unwrap().selection.objects[0];
    let edge = vectorcraft_tools::builder::edges(s.active().unwrap().doc.node(group).unwrap())[0].id;
    s.execute("select.set", &json!({"ids": [group.0, edge.0]})).unwrap();
    let st = s.active().unwrap();
    let covered = live_paint_covered(&st.doc, &st.selection.objects);
    assert!(covered.contains(&edge));
    for _ in 0..2 {
        assert_eq!(st.selection_live_paint_covered(&st.selection.objects), covered);
    }
}

/// Random selections of a document with nested groups answer as a walk does.
#[test]
fn random_selections_match_a_walk_of_the_document() {
    let (doc, rects) = big(3, 12, 6);
    let mut s = state(doc);
    let groups: Vec<NodeId> = s.active().unwrap().doc.layers.iter().flat_map(|l| l.children().unwrap().iter().map(|g| g.id)).collect();
    let layers: Vec<NodeId> = s.active().unwrap().doc.layers.iter().map(|l| l.id).collect();
    let all: Vec<NodeId> = rects.iter().chain(&groups).chain(&layers).copied().chain([NodeId(999_999)]).collect();
    let mut r = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |n: usize| {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        (r % n as u64) as usize
    };
    for round in 0..200 {
        let count = 1 + next(if round % 10 == 0 { all.len() } else { 6 });
        let sel: Vec<NodeId> = (0..count).map(|_| all[next(all.len())]).collect();
        let st = s.active_mut().unwrap();
        st.selection.objects = sel.clone();
        agree(s.active().unwrap(), &[], &format!("round {round}: {sel:?}"));
    }
}

/// With an Appearance row active and many objects selected, the opacity proxy (read on every repaint of the Color
/// Wheel panel) and `first_edited` match only the targets they read against the first object's stack, not every
/// target, and still answer with the first object's row.
#[test]
fn an_active_row_matches_only_the_targets_read() {
    use super::super::appearance::{ItemTarget, first_edited, stacks_matched};
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 612, "height": 792})).unwrap();
    let ids: Vec<NodeId> = (0..30).map(|i| rect(&mut s, f64::from(i) * 25.0, "#ff0000", "#0000ff")).collect();
    s.execute("paint.setFill", &json!({"ids": [ids[0].0], "opacity": 40})).unwrap();
    s.execute("select.set", &json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
    let fill = s.active().unwrap().doc.node(ids[0]).unwrap().appearance.items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": fill})).unwrap();
    assert_eq!(s.appearance_item(), Some(fill));

    let before = stacks_matched();
    assert!((s.proxy_opacity(false).unwrap() - 0.4).abs() < 1e-6, "the first object's fill opacity");
    assert!(stacks_matched() - before <= 1, "proxy_opacity matched {} stacks for {} targets", stacks_matched() - before, ids.len());

    let row = ItemTarget::active(fill);
    let before = stacks_matched();
    assert_eq!(first_edited(&s, row, None, &ids), Some((ids[0], row)));
    assert!(stacks_matched() - before <= 1, "first_edited matched {} stacks for {} targets", stacks_matched() - before, ids.len());

    // Reading every target still matches each one but the first.
    let before = stacks_matched();
    assert_eq!(row.per_target(&s, &ids).len(), ids.len());
    assert_eq!(stacks_matched() - before, ids.len() as u64 - 1);
}

/// The CPU time this thread has used, from Linux's scheduler statistics; `None` elsewhere.
fn thread_cpu() -> Option<std::time::Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    stat.split_whitespace().next()?.parse().ok().map(std::time::Duration::from_nanos)
}

/// The time `f` takes: this thread's CPU time where Linux reports it, otherwise the wall clock.
fn time(f: impl FnOnce()) -> std::time::Duration {
    match thread_cpu() {
        Some(before) => {
            f();
            thread_cpu().map_or(std::time::Duration::ZERO, |after| after.saturating_sub(before))
        }
        None => {
            let start = std::time::Instant::now();
            f();
            start.elapsed()
        }
    }
}

/// The time of `proxy_mixed` against a walk of the document, on 50,000 rectangles in 500 groups on
/// 5 layers: `cargo test --release -p vectorcraft-engine --lib proxy_mixed_timing -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run by hand"]
fn proxy_mixed_timing() {
    let (doc, rects) = big(5, 100, 100);
    let mut s = state(doc);
    let groups: Vec<NodeId> = s.active().unwrap().doc.layers.iter().flat_map(|l| l.children().unwrap().iter().map(|g| g.id)).collect();
    let cases: [(&str, Vec<NodeId>); 5] = [
        ("1 object", vec![rects[25_000]]),
        ("2 objects, different fills", vec![rects[10], rects[40_001]]),
        ("a group of 100", vec![groups[250]]),
        ("all 500 groups", groups.clone()),
        ("all 50,000 objects", rects.clone()),
    ];
    const CALLS: usize = 200;
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    println!("proxy_mixed_timing: {}", if thread_cpu().is_some() { "thread CPU time" } else { "wall clock" });
    println!("| Selection | Id cache | Walk (µs/call) | Id cache (µs/call) | Runs (walk / id cache, µs) |");
    println!("|---|---|---|---|---|");
    for (name, sel) in &cases {
        for cold in [false, true] {
            let st = s.active_mut().unwrap();
            st.selection.objects = sel.clone();
            let st = s.active().unwrap();
            assert_eq!(st.proxy_mixed_with(None, &[]), walked(st, None, &[]), "{name}");
            let (mut old, mut new) = (vec![], vec![]);
            let calls = if cold { CALLS / 10 } else { CALLS };
            for _ in 0..7 {
                for (times, use_walk) in [(&mut old, true), (&mut new, false)] {
                    let d = time(|| {
                        for _ in 0..calls {
                            if cold {
                                st.doc.drop_lookup_cache();
                            }
                            std::hint::black_box(if use_walk { walked(st, None, &[]) } else { st.proxy_mixed_with(None, &[]) });
                        }
                    });
                    times.push(d.as_secs_f64() * 1e6 / calls as f64);
                }
            }
            let runs = |v: &[f64]| v.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>().join(" ");
            println!(
                "| {name} | {} | {:.1} | {:.1} | {} / {} |",
                if cold { "dropped before each call" } else { "built" },
                median(old.clone()),
                median(new.clone()),
                runs(&old),
                runs(&new)
            );
        }
    }
}

/// The unchanged-paint check reads complete picked mesh paints, and invalid picks fall back to the
/// object's paint without indexing outside the mesh.
#[test]
fn proxy_shows_all_compares_picked_mesh_points() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let mesh = rect(&mut s, 10.0, "#ff0000", "#000000");
    s.execute("object.mesh.create", &json!({"ids": [mesh.0], "rows": 1, "cols": 1})).unwrap();
    s.select_tool("directSelection", Default::default()).unwrap();
    for index in [0, 1] {
        s.execute("object.mesh.setPointColor", &json!({"id": mesh.0, "index": index, "color": "#ff0000"})).unwrap();
    }
    s.set_tool_option("meshPoints", &json!([{"id": mesh.0, "index": 0}, {"id": mesh.0, "index": 1}]));
    assert_eq!(s.fill_mesh_points(), vec![(mesh, vec![0, 1])]);
    assert!(s.proxy_shows_all(false));
    s.execute("object.mesh.setPointColor", &json!({"id": mesh.0, "index": 1, "color": "#0000ff"})).unwrap();
    assert!(!s.proxy_shows_all(false));
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    for index in [0, 1] {
        s.execute("object.mesh.setPointColor", &json!({"id": mesh.0, "index": index, "swatch": "Ink", "tint": 40})).unwrap();
    }
    assert!(s.proxy_shows_all(false), "matching linked points share the complete proxy paint");
    let color = s.proxy_paints().0.color().unwrap();
    s.execute("object.mesh.setPointColor", &json!({"id": mesh.0, "index": 1, "color": color.to_rgb()})).unwrap();
    let NodeKind::Mesh(points) = &s.doc().unwrap().doc.node(mesh).unwrap().kind else { panic!("a gradient mesh") };
    assert_eq!(points.points[0].paint().color(), points.points[1].paint().color());
    assert!(!s.proxy_shows_all(false), "equal colors with different swatch links are different paints");
    s.set_tool_option("meshPoints", &json!([{"id": mesh.0, "index": 999_999}]));
    assert!(s.fill_mesh_points().is_empty());
    assert!(s.proxy_shows_all(false), "invalid picks leave the proxy on the whole object's paint");
}

/// The document, its selection and how many undo and redo steps it has.
fn document_and_steps(s: &Session) -> (Arc<Document>, Selection, usize, usize) {
    let st = s.doc().unwrap();
    (st.doc.clone(), st.selection.clone(), st.history.undo.len(), st.history.redo.len())
}

/// The first of `transparency.set`'s two edits on `id`: its fill row at 60 %.
fn set_fill_row(s: &mut Session, id: NodeId) -> crate::Result<serde_json::Value> {
    s.execute("appearance.setItem", &json!({"ids": [id.0], "index": 0, "opacity": 60}))
}

/// When the second of two edits run as one is refused, the first one goes too: the document, the
/// selection, Undo and Redo are as they were, in an open undo group and during an interaction as well.
#[test]
fn a_refused_second_edit_takes_the_first_one_back() {
    for around in ["nothing", "undo group", "interaction"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = rect(&mut s, 10.0, "#ff0000", "#000000");
        s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 30})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        match around {
            "undo group" => s.begin_undo_group(),
            "interaction" => s.begin_interaction("Opacity").unwrap(),
            _ => {}
        }
        let before = document_and_steps(&s);
        assert_eq!(before.3, 1, "{around}: a step to redo");
        let r = s.run_nested(|s| {
            super::edits_as_one(s, |s| {
                set_fill_row(s, id)?;
                assert_eq!(s.doc()?.doc.node(id).unwrap().appearance.items[0].opacity(), 0.6, "{around}: the first edit was made");
                s.execute("object.setProps", &json!({"ids": [id.0], "opacity": "half"}))
            })
        });
        assert!(r.is_err(), "{around}");
        assert!(document_and_steps(&s) == before, "{around}");
        assert_eq!(s.doc().unwrap().interaction.is_some(), around == "interaction");
        assert_eq!(s.doc().unwrap().undo_group.is_some(), around == "undo group");
    }
}

/// Two edits run as one: the fill row of `id`, then a refused edit of the object.
fn refused_second_edit(s: &mut Session, id: NodeId) {
    let r = s.run_nested(|s| {
        super::edits_as_one(s, |s| {
            set_fill_row(s, id)?;
            s.execute("object.setProps", &json!({"ids": [id.0], "opacity": "half"}))
        })
    });
    assert!(r.is_err());
}

/// At the undo step limit, two edits of which the second is refused leave the oldest undo step in
/// place, in an open undo group too. When both are made, one step comes and the oldest one goes.
#[test]
fn a_refused_second_edit_at_the_step_limit_keeps_the_oldest_step() {
    for group in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = rect(&mut s, 10.0, "#ff0000", "#000000");
        if group {
            s.begin_undo_group();
        }
        let history = &mut s.doc_mut().unwrap().history;
        let limit = history.undo.len();
        history.limit = limit;
        let oldest = history.undo[0].doc.clone();
        let before = document_and_steps(&s);
        refused_second_edit(&mut s, id);
        assert!(document_and_steps(&s) == before, "group: {group}");
        assert!(Arc::ptr_eq(&s.doc().unwrap().history.undo[0].doc, &oldest), "group: {group}");

        s.run_nested(|s| {
            super::edits_as_one(s, |s| {
                set_fill_row(s, id)?;
                s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 40}))
            })
        })
        .unwrap();
        let history = &s.doc().unwrap().history;
        assert_eq!((history.limit, history.undo.len()), (limit, limit), "group: {group}");
        assert!(!Arc::ptr_eq(&history.undo[0].doc, &oldest), "group: {group}: the oldest step went");
    }
}

/// A refused second edit leaves the interaction's step naming its objects as before: a move still
/// names its rectangle, and a step that an earlier edit left with a plain name keeps it.
#[test]
fn a_refused_second_edit_leaves_the_name_of_the_interactions_step() {
    for (plain, name) in [(false, "Move Rectangle"), (true, "Move")] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = rect(&mut s, 10.0, "#ff0000", "#000000");
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.begin_interaction("Move").unwrap();
        s.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        if plain {
            s.run_nested(|s| s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 40}))).unwrap();
        }
        refused_second_edit(&mut s, id);
        s.commit_interaction().unwrap();
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().described(), name);
    }
}

/// A panic in the second edit takes the first one back and closes the undo group the two ran in:
/// the edits after it are steps of their own.
#[test]
fn a_panicking_second_edit_leaves_no_undo_group_open() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = rect(&mut s, 10.0, "#ff0000", "#000000");
    let before = document_and_steps(&s);
    let r = s.run_guarded("test.panic", |s| {
        super::edits_as_one(s, |s| {
            set_fill_row(s, id)?;
            panic!("boom")
        })
    });
    assert!(matches!(r, Err(EngineError::Internal { .. })), "{r:?}");
    assert!(document_and_steps(&s) == before);
    assert!(s.doc().unwrap().undo_group.is_none());
    for opacity in [50, 40] {
        s.execute("object.setProps", &json!({"ids": [id.0], "opacity": opacity})).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), before.2 + 2);
}
