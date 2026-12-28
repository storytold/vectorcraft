//! Brushes and symbols: commands, tools, rendering and persistence.

use serde_json::json;
use vectorcraft_doc::Node;

use crate::*;

include!("support/brushsym.rs");

/// `brush.freehand` takes the keys of `path.freehand` and `brush`, and refuses any other key with
/// the nearest key it takes, before it draws.
#[test]
fn brush_freehand_refuses_unknown_keys() {
    let spec = crate::cmd::find_command("brush.freehand").unwrap();
    let mut keys = crate::cmd::params::accepted_keys(spec.params).expect("the description names every key");
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["brush", "closed", "connect", "dot", "extend", "fidelity", "fill", "fit", "keepSelected", "points", "preview", "redraw", "select", "style"]
    );
    let mut s = session();
    let a = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    select(&mut s, &[a]);
    let points = json!([[10, 10], [60, 40], [120, 10]]);
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute("brush.freehand", &json!({"points": points, "brsuh": "Charcoal"})).expect_err("a misspelled key is refused");
    assert!(e.to_string().contains("unknown parameter `brsuh`; did you mean `brush`?"), "{e}");
    assert!(*s.doc().unwrap().doc == *before, "the document stays");
    assert_eq!(selected(&s), [a], "the selection stays");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    let every = json!({
        "points": points, "fidelity": 2.0, "fit": true, "closed": false, "style": "brush", "fill": false, "keepSelected": true,
        "extend": null, "connect": null, "redraw": null, "brush": "Charcoal"
    });
    let id = NodeId(s.execute("brush.freehand", &every).unwrap()["id"].as_u64().unwrap());
    assert_eq!(brush_of(&s, id).as_deref(), Some("Charcoal"));
}
