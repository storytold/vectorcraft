//! The script object model's swatches, color groups, spots, symbols, graphic styles and brushes.

use serde_json::{Value, json};

use crate::*;

include!("support/script_dom_resources.rs");

#[test]
fn a_discarded_batch_keeps_the_original_swatch_object() {
    let (mut s, _) = doc();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#336699"})).unwrap();
    let reply = run(
        &mut s,
        r#"
        var d = app.activeDocument;
        var ink = d.swatches.getByName('Ink');
        vc.run('command.batch', {discard: true, commands: [
            {command: 'swatch.edit', params: {name: 'Ink', newName: 'Temporary'}},
            {command: 'swatch.delete', params: {name: 'Temporary'}}
        ]});
        vc.log([ink.name, ink.color.red]);
        "#,
    )
    .unwrap();
    assert_eq!(reply["log"], json!([["Ink", 51]]));
}

#[test]
fn reading_gradient_stops_is_charged_for_the_stops() {
    let (mut s, _) = doc();
    let stops: Vec<Value> = (0..=200).map(|i| json!({"offset": f64::from(i) / 200.0, "color": "#336699"})).collect();
    s.execute("swatch.new", &json!({"name": "Long", "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    let source = "var t = app.activeDocument.gradients.getByName('Long').gradientStops; for (var i = 0; i < 100; i++) t.length;";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(20_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("100 reads of 201 stops ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

#[test]
fn listing_spots_is_charged_for_every_swatch_it_looks_at() {
    let (mut s, _) = doc();
    for i in 0..300 {
        s.execute("swatch.new", &json!({"name": format!("P{i}"), "color": "#336699"})).unwrap();
    }
    let source = "var d = app.activeDocument; for (var i = 0; i < 100; i++) d.spots.length;";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(20_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("100 listings of 300 process swatches ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

#[test]
fn a_batch_that_fails_is_charged_for_the_swatches_its_steps_compared() {
    let (mut s, _) = doc();
    for i in 0..1000 {
        s.execute("swatch.new", &json!({"name": format!("P{i}"), "color": "#336699"})).unwrap();
    }
    let source = "var d = app.activeDocument, w = d.swatches.getByName('P0'); for (var i = 0; i < 30; i++) {\
                  try { vc.run('command.batch', {commands: [{command: 'swatch.edit', params: {name: 'P1', color: i % 2 ? '#112233' : '#445566'}},\
                  {command: 'swatch.edit', params: {name: 'No such swatch', color: '#000000'}}]}); } catch (e) {} }";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(20_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("30 failed batches over 1000 swatches ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
    let source = "var w = app.activeDocument.swatches.getByName('P0');\
                  vc.run('command.batch', {commands: [{command: 'swatch.edit', params: {name: 'P1', color: '#112233'}},\
                  {command: 'swatch.edit', params: {name: 'No such swatch', color: '#000000'}}]});";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(3000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("a failed batch over 1000 swatches ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "the scan budget error takes precedence over the missing swatch: {e}");
}

#[test]
fn reading_every_swatch_by_index_lists_the_swatches_once() {
    let (mut s, _) = doc();
    for i in 0..1000 {
        s.execute("swatch.new", &json!({"name": format!("P{i}"), "color": "#336699"})).unwrap();
    }
    let source =
        "var w = app.activeDocument.swatches, n = w.length, read = 0; for (var i = 0; i < n; i++) if (w[i]) read++; vc.log(read == n && n > 1000);";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(200_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let r = r.unwrap_or_else(|e| panic!("reading 1000 swatches by index: {e}"));
    assert_eq!(r["log"], json!([true]));
    let source = "var w = app.activeDocument.swatches, n = w.length; for (var i = 0; i < n; i++) { w[i]; app.activeDocument.swatches.add(); }";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(200_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("reading after each change listed the swatches once: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "a read after a change lists the swatches again and is charged: {e}");
}

#[test]
fn remove_all_is_charged_for_the_records_it_looks_at() {
    let (mut s, _) = doc();
    for i in 0..1000 {
        s.execute("swatch.new", &json!({"name": format!("P{i}"), "color": "#336699"})).unwrap();
    }
    let source = "var d = app.activeDocument; for (var i = 0; i < 100; i++) d.spots.removeAll();";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(20_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("100 removeAll() calls over 1000 process swatches ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
    let colors: Vec<String> = (0..500).map(|i| format!("#{:06x}", i * 31)).collect();
    s.execute("swatch.newGroup", &json!({"name": "Many", "colors": colors})).unwrap();
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(3000)));
    let r = run(&mut s, "app.activeDocument.swatchGroups.removeAll();");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("removing a group of 500 swatches ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "the group's swatches are charged: {e}");
}

#[test]
fn a_new_resource_past_the_object_limit_is_not_kept() {
    let (mut s, a) = doc();
    let before = resources(&s);
    let steps = undo_steps(&s);
    crate::script::TEST_MAX_SLOTS.with(|m| m.set(Some(1)));
    let out = run(
        &mut s,
        "var d = app.activeDocument, p = d.pathItems[0], k = d.swatches[0], out = [];\
         var calls = [function () { d.swatches.add(); }, function () { d.spots.add(); }, function () { d.swatchGroups.add(); },\
         function () { d.symbols.add(p); }];\
         for (var i = 0; i < calls.length; i++) { try { calls[i](); out.push('made'); } catch (e) { out.push(e.message.indexOf('at most 1 ') >= 0); } }\
         vc.log(out);",
    );
    crate::script::TEST_MAX_SLOTS.with(|m| m.set(None));
    assert_eq!(out.unwrap()["log"], json!([[true, true, true, true]]));
    assert_eq!((resources(&s), undo_steps(&s)), (before, steps), "no new resource is kept");
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "keepArt": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    crate::script::TEST_MAX_SLOTS.with(|m| m.set(Some(1)));
    let out = run(
        &mut s,
        "var d = app.activeDocument, m = d.symbols.getByName('Mark');\
         try { m.duplicate(); vc.log('made'); } catch (e) { vc.log(e.message.indexOf('at most 1 ') >= 0); } vc.log(d.symbols.length);",
    );
    crate::script::TEST_MAX_SLOTS.with(|m| m.set(None));
    assert_eq!(out.unwrap()["log"], json!([true, 1]), "the duplicate is not kept");
}

#[test]
fn a_placed_symbol_instance_with_a_large_id_keeps_its_id() {
    let (mut s, a) = doc();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Mark", "keepArt": true})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let out = log(&mut s, "var d = app.activeDocument, i = d.symbolItems.add(d.symbols.getByName('Mark')); i.name = 'big'; vc.log(i.name);");
    assert_eq!(out, vec![json!("big")]);
    assert_eq!(s.active().unwrap().doc.node(NodeId(big)).and_then(|n| n.name.clone()).as_deref(), Some("big"));
}

#[test]
fn editing_swatch_colors_is_charged_for_the_swatches_each_change_compares() {
    let (mut s, _) = doc();
    for i in 0..1000 {
        s.execute("swatch.new", &json!({"name": format!("P{i}"), "color": "#336699"})).unwrap();
    }
    let source = "var w = app.activeDocument.swatches.getByName('P0'), a = new RGBColor(), b = new RGBColor(); b.red = 200;\
                  for (var i = 0; i < 30; i++) w.color = i % 2 ? a : b;";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(20_000)));
    let r = run(&mut s, source);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("30 swatch color edits over 1000 swatches ran: {r}")).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}
