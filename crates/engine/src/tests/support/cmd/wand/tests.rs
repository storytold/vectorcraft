fn rect(s: &mut Session, x: f64, fill: &str, stroke_w: f64) -> u64 {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": fill})).unwrap();
    s.execute("stroke.set", &json!({"weight": stroke_w})).unwrap();
    id
}

fn selected(s: &Session) -> Vec<u64> {
    let st = s.doc().unwrap();
    st.selection.in_paint_order(&st.doc).iter().map(|i| i.0).collect()
}
