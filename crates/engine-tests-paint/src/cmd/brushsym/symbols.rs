use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use serde_json::json;
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_engine::Session;

mod tests {
    use super::*;

    #[test]
    fn linked_duplicates_share_one_definition_and_can_be_unlinked() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        session.execute("shape.rectangle", &json!({"x": 50, "y": 40, "width": 20, "height": 30})).unwrap();
        let undo = session.doc().unwrap().history.undo.len();
        let result = session.execute("symbol.duplicateLinked", &json!({"dx": 100, "dy": 0})).unwrap();
        let original = NodeId(result["original"].as_u64().unwrap());
        let copy = NodeId(result["id"].as_u64().unwrap());
        let name = result["name"].as_str().unwrap();
        let st = session.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        assert_eq!(st.doc.symbols.len(), 1);
        let source_xf = match &st.doc.node(original).unwrap().kind {
            NodeKind::SymbolInstance { symbol, xf } if symbol == name => *xf,
            other => panic!("expected linked source, got {other:?}"),
        };
        let copy_xf = match &st.doc.node(copy).unwrap().kind {
            NodeKind::SymbolInstance { symbol, xf } if symbol == name => *xf,
            other => panic!("expected linked copy, got {other:?}"),
        };
        assert_eq!(copy_xf, Affine::translate(Vec2::new(100.0, 0.0)) * source_xf);
        assert_eq!(st.selection.objects, vec![copy]);
        let again = session.execute("symbol.duplicateLinked", &json!({"dx": 100, "dy": 0})).unwrap();
        assert_eq!(again["name"], name);
        assert_eq!(session.doc().unwrap().doc.symbols.len(), 1, "duplicating an instance keeps its definition");
        let unlinked = session.execute("symbol.breakLink", &json!({})).unwrap();
        let unlinked = NodeId(unlinked["ids"][0].as_u64().unwrap());
        let d = &session.doc().unwrap().doc;
        assert!(!matches!(d.node(unlinked).unwrap().kind, NodeKind::SymbolInstance { .. }));
        assert!(matches!(d.node(original).unwrap().kind, NodeKind::SymbolInstance { .. }));
        assert!(matches!(d.node(copy).unwrap().kind, NodeKind::SymbolInstance { .. }));
    }

    /// Objects listed front to back with their layer, one of them twice, keep their stacking order in the symbol,
    /// and the instance goes where the frontmost one was, in front of the unselected object
    /// between them, as Group places its group.
    #[test]
    fn linked_duplicates_of_listed_ids_keep_the_stacking_order() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let [back, between, front, above] = [50, 60, 70, 80].map(|x| {
            session.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": 30, "height": 30})).unwrap();
            session.doc().unwrap().selection.objects[0]
        });
        let layer = session.doc().unwrap().doc.layers[0].id;
        let result = session.execute("symbol.duplicateLinked", &json!({"ids": [layer.0, front.0, back.0, front.0]})).unwrap();
        let original = NodeId(result["original"].as_u64().unwrap());
        let d = &session.doc().unwrap().doc;
        let lefts: Vec<f64> = d.symbols[0].art.children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect();
        assert_eq!(lefts.len(), 2, "each listed object is taken once");
        assert!(lefts[0] < lefts[1], "the back object stays behind the front one: {lefts:?}");
        let place = |id| d.position(id).unwrap().1;
        assert!(place(between) < place(original) && place(original) < place(above));
    }

    #[test]
    fn linked_duplicate_refuses_explicit_locked_art_without_an_edit() {
        for lock_layer in [false, true] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let ids = [50, 60].map(|x| {
                session.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": 30, "height": 30})).unwrap();
                session.doc().unwrap().selection.objects[0]
            });
            let st = session.doc_mut().unwrap();
            let d = Arc::make_mut(&mut st.doc);
            let locked = if lock_layer { d.layers[0].id } else { ids[0] };
            d.node_mut(locked).unwrap().locked = true;
            let before = (st.doc.clone(), st.selection.objects.clone(), st.history.undo.len());
            let params = if lock_layer { json!({"id": ids[0].0}) } else { json!({"ids": [ids[1].0, ids[0].0]}) };
            let error = session.execute("symbol.duplicateLinked", &params).unwrap_err().to_string();
            assert!(error.contains("hidden or locked"), "{error}");
            let st = session.doc().unwrap();
            assert!(Arc::ptr_eq(&before.0, &st.doc), "no symbol or art was changed");
            assert_eq!((&st.selection.objects, st.history.undo.len()), (&before.1, before.2));
        }
    }

    /// A listed path in a compound path nested in another stands for the outer one, so the instance
    /// goes on the layer and not inside a compound, where it would not be drawn.
    #[test]
    fn a_linked_duplicate_of_a_compound_member_takes_the_outermost_compound() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let (layer, compound, member) = {
            let d = Arc::make_mut(&mut session.doc_mut().unwrap().doc);
            let mut rect = |x: f64| {
                let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 40.0, x + 30.0, 70.0));
                Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance::default())
            };
            let (inner_art, loose) = (rect(50.0), rect(90.0));
            let member = inner_art.id;
            let mut compound = |children: Vec<Node>| {
                let kind = NodeKind::Compound { children: children.into_iter().map(Arc::new).collect(), rule: craft_geom::FillRule::NonZero };
                Node::new(d.alloc_id(), kind)
            };
            let inner = compound(vec![inner_art]);
            let outer = compound(vec![inner, loose]);
            let layer = d.layers[0].id;
            (layer, d.insert(Some(layer), usize::MAX, outer).unwrap(), member)
        };
        let result = session.execute("symbol.duplicateLinked", &json!({"ids": [member.0]})).unwrap();
        let original = NodeId(result["original"].as_u64().unwrap());
        let d = &session.doc().unwrap().doc;
        assert!(d.node(compound).is_none(), "the outer compound became the instance");
        assert!(matches!(d.symbols[0].art.kind, NodeKind::Compound { .. }));
        assert_eq!(d.position(original).unwrap().0, Some(layer));
    }

    /// A clipping path is refused and the document stays as it was; its whole clip group is taken.
    #[test]
    fn a_linked_duplicate_of_a_clipping_path_is_refused() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids = [50, 60].map(|x| {
            session.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": 30, "height": 30})).unwrap();
            session.doc().unwrap().selection.objects[0].0
        });
        session.execute("select.set", &json!({"ids": ids})).unwrap();
        let group = NodeId(session.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
        let before = session.doc().unwrap().doc.clone();
        let clip = before.node(group).unwrap().clipping_path().unwrap().id;
        let err = session.execute("symbol.duplicateLinked", &json!({"ids": [clip.0]})).unwrap_err().to_string();
        assert!(err.contains("a clipping path can't become a linked symbol"), "{err}");
        assert!(Arc::ptr_eq(&before, &session.doc().unwrap().doc), "nothing changed");
        session.execute("symbol.duplicateLinked", &json!({"ids": [group.0]})).unwrap();
        assert!(session.doc().unwrap().doc.symbols[0].art.clips());
    }

    /// A 400 × 300 document with rectangles 30 pt square whose left edges are at `lefts`, back to front.
    fn squares<const N: usize>(lefts: [i32; N]) -> (Session, [NodeId; N]) {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids = lefts.map(|x| {
            session.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": 30, "height": 30})).unwrap();
            session.doc().unwrap().selection.objects[0]
        });
        (session, ids)
    }

    /// Adds a symbol named "Mark" of a rectangle that it then deletes, for `symbol.update` to redefine.
    fn add_mark(session: &mut Session) {
        let id = session.execute("shape.rectangle", &json!({"x": 200, "y": 200, "width": 10, "height": 10})).unwrap()["id"].clone();
        let made = session.execute("symbol.new", &json!({"ids": [id], "name": "Mark"})).unwrap();
        session.execute("select.set", &json!({"ids": [made["id"]]})).unwrap();
        session.execute("edit.clear", &json!({})).unwrap();
    }

    /// The left edges of the objects of `art`, back to front.
    fn lefts(art: &Node) -> Vec<f64> {
        art.children().unwrap().iter().map(|n| n.geometric_bounds().unwrap().x0).collect()
    }

    /// Objects listed front to back with their layer, one of them twice, are each taken once in
    /// their stacking order, and the instance goes where the frontmost one was, in one undo step.
    #[test]
    fn a_symbol_of_listed_ids_keeps_the_stacking_order() {
        for command in ["symbol.new", "symbol.update"] {
            let (mut session, [back, between, front, above]) = squares([50, 60, 70, 80]);
            add_mark(&mut session);
            let undo = session.doc().unwrap().history.undo.len();
            let layer = session.doc().unwrap().doc.layers[0].id;
            let made = session.execute(command, &json!({"name": "Mark", "ids": [layer.0, front.0, back.0, front.0]})).unwrap();
            let id = NodeId(made["id"].as_u64().unwrap());
            let st = session.doc().unwrap();
            assert_eq!(st.history.undo.len(), undo + 1, "{command}: one undo step");
            let symbol = if command == "symbol.new" { st.doc.symbols.last() } else { st.doc.symbols.first() };
            let lefts = lefts(&symbol.unwrap().art);
            assert_eq!(lefts.len(), 2, "{command}: each listed object is taken once");
            assert!(lefts[0] < lefts[1], "{command}: the back object stays behind the front one: {lefts:?}");
            let place = |id| st.doc.position(id).unwrap().1;
            assert!(place(between) < place(id) && place(id) < place(above), "{command}: the instance is where the front object was");
        }
    }

    /// A listed path in a compound path stands for the compound path, so the instance goes on the
    /// layer and not inside the compound path, where it would not be drawn.
    #[test]
    fn a_symbol_of_a_compound_member_takes_the_compound_path() {
        for command in ["symbol.new", "symbol.update"] {
            let (mut session, ids) = squares([50, 100]);
            add_mark(&mut session);
            session.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
            session.execute("object.compoundPath.make", &json!({})).unwrap();
            let compound = session.doc().unwrap().selection.objects[0];
            let member = session.doc().unwrap().doc.node(compound).unwrap().children().unwrap()[0].id;
            session.execute("select.none", &json!({})).unwrap();
            let made = session.execute(command, &json!({"name": "Mark", "ids": [member.0]})).unwrap();
            let d = &session.doc().unwrap().doc;
            assert!(d.node(compound).is_none(), "{command}: the compound path became the instance");
            let at = d.position(NodeId(made["id"].as_u64().unwrap())).unwrap().0;
            assert_eq!(at, Some(d.layers[0].id), "{command}: the instance is on the layer");
        }
    }

    /// A clipping path can't be replaced by an instance, which would clip nothing: it is refused
    /// and the document stays as it was. With `keepArt` it stays in place, so its art is taken.
    #[test]
    fn a_symbol_of_a_clipping_path_is_refused_unless_the_art_is_kept() {
        for command in ["symbol.new", "symbol.update"] {
            let (mut session, ids) = squares([50, 60]);
            add_mark(&mut session);
            session.execute("select.set", &json!({"ids": ids.map(|id| id.0)})).unwrap();
            let group = NodeId(session.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
            let before = session.doc().unwrap().doc.clone();
            let undo = session.doc().unwrap().history.undo.len();
            let clip = before.node(group).unwrap().clipping_path().unwrap().id;
            let err = session.execute(command, &json!({"name": "Mark", "ids": [clip.0]})).unwrap_err().to_string();
            assert!(err.contains("a clipping path can't become a symbol instance"), "{command}: {err}");
            assert!(Arc::ptr_eq(&before, &session.doc().unwrap().doc), "{command}: nothing changed");
            assert_eq!(session.doc().unwrap().history.undo.len(), undo, "{command}: no undo step");
            session.execute(command, &json!({"name": "Mark", "ids": [clip.0], "keepArt": true})).unwrap();
            assert!(session.doc().unwrap().doc.node(group).unwrap().clips(), "{command}: the group still clips");
        }
    }

    /// The commands that make one piece of art from `ids` refuse an id that names no object, and
    /// take nothing of the ids beside it.
    #[test]
    fn art_of_an_id_that_names_no_object_is_refused() {
        let (mut session, [id]) = squares([50]);
        add_mark(&mut session);
        let before = session.doc().unwrap().doc.clone();
        for (command, mut params) in [
            ("symbol.new", json!({"name": "Mark"})),
            ("symbol.update", json!({"name": "Mark"})),
            ("brush.new", json!({"type": "art", "name": "Mark"})),
            ("brush.new", json!({"type": "calligraphic", "name": "Mark"})),
            ("brush.selectionArt", json!({})),
            ("graph.design", json!({"new": "Mark"})),
            ("threeD.addGraphic", json!({"name": "Mark"})),
        ] {
            params["ids"] = json!([id.0, 999_999]);
            let err = session.execute(command, &params).unwrap_err().to_string();
            assert!(err.contains("999999"), "{command}: {err}");
            assert!(Arc::ptr_eq(&before, &session.doc().unwrap().doc), "{command}: nothing changed");
        }
    }

    /// `brush.selectionArt`, which answers the art `brush.new` takes, gives objects listed front to
    /// back in their stacking order and each once.
    #[test]
    fn brush_art_of_listed_ids_keeps_the_stacking_order() {
        let (mut session, [back, front]) = squares([50, 70]);
        let answer = session.execute("brush.selectionArt", &json!({"ids": [front.0, back.0, front.0]})).unwrap();
        let art: Node = serde_json::from_value(answer["art"].clone()).unwrap();
        assert_eq!(lefts(&art), [50.0, 70.0]);
    }
}
