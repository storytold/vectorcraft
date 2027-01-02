/// A clip group in a document, by what its clipping type has.
pub(crate) struct TypeClip {
    pub name: String,
    pub session: Session,
    /// The clip group.
    pub mask: NodeId,
}

/// A change to the type that clips.
type Change = fn(&mut TextObject);

fn bars(t: &mut TextObject) {
    for r in &mut t.runs {
        (r.style.underline, r.style.strikethrough) = (true, true);
    }
}

fn painted(t: &mut TextObject) {
    bars(t);
    for r in &mut t.runs {
        r.style.fill = Paint::solid(Color::from_hex("#ff0000").unwrap());
        (r.style.stroke, r.style.stroke_width) = (Paint::solid(Color::from_hex("#00a000").unwrap()), 3.0);
    }
}

/// Scaled unevenly: the outlines of its characters' strokes are shapes of their own.
fn uneven(t: &mut TextObject) {
    painted(t);
    t.xf *= Affine::scale_non_uniform(1.0, 1.5);
}

fn color_glyphs(t: &mut TextObject) {
    for r in &mut t.runs {
        (r.style.font_family, r.style.font_style) = (vectorcraft_text::test_fonts::colr_family(false).into(), "Regular".into());
    }
}

fn painted_color_glyphs(t: &mut TextObject) {
    painted(t);
    color_glyphs(t);
}

fn framed(t: &mut TextObject) {
    painted(t);
    let paint = |hex| Paint::solid(Color::from_hex(hex).unwrap());
    t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(paint("#ffff00"), paint("#ff00ff"), 4.0)));
}

/// Clip groups of a blue rectangle, with type of each kind as the clipping path and in a group or
/// repeat that is the clipping path, flat and on a perspective plane. The caller holds
/// [`crate::adding_fonts`].
pub(crate) fn type_clips() -> Vec<TypeClip> {
    vectorcraft_text::FontDb::global().add_font(vectorcraft_text::test_fonts::colr_font(false).unwrap());
    let kinds: [(&str, Change); 6] = [
        ("bars", bars),
        ("painted", painted),
        ("uneven", uneven),
        ("color glyphs", color_glyphs),
        ("painted color glyphs", painted_color_glyphs),
        ("framed", framed),
    ];
    let mut out = vec![];
    for (kind, change) in kinds {
        for (holder, perspective) in [(None, false), (None, true), (Some("group"), false), (Some("group"), true), (Some("repeat.grid"), false)] {
            // Type with a painted frame does not go on a plane.
            if perspective && kind == "framed" {
                continue;
            }
            let (session, mask) = type_clip(change, kind == "framed", holder, perspective);
            out.push(TypeClip { name: format!("{kind}, in {holder:?}, perspective {perspective}"), session, mask });
        }
    }
    out
}

/// A clip group of type with `change`, the type `area` type, in what `object.{holder}` makes of it
/// and on a `perspective` plane.
fn type_clip(change: Change, area: bool, holder: Option<&str>, perspective: bool) -> (Session, NodeId) {
    let id = |v: serde_json::Value| NodeId(v["id"].as_u64().unwrap());
    let (mut s, rect) = crate::tests_persp_select::persp_session();
    s.execute("edit.clear", &json!({"ids": [rect.0]})).unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 300, "height": 250})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [art.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [art.0]})).unwrap();
    let mut params = json!({"x": 430, "y": 400, "text": "HE O", "size": 64});
    if area {
        params["area"] = json!({"width": 220, "height": 110});
    }
    let text = id(s.execute("text.create", &params).unwrap());
    if perspective {
        s.execute("perspective.attach", &json!({"ids": [text.0], "plane": "right"})).unwrap();
    }
    let mut clip = text;
    if let Some(holder) = holder {
        s.execute("select.set", &json!({"ids": [text.0]})).unwrap();
        clip = id(s.execute(&format!("object.{holder}"), &json!({})).unwrap());
    }
    // Make Clipping Mask takes no live object: a path stands in for it.
    let live = holder.is_some_and(|h| h.starts_with("repeat")).then_some(clip);
    if live.is_some() {
        clip = id(s.execute("shape.rectangle", &json!({"x": 400, "y": 250, "width": 20, "height": 20})).unwrap());
    }
    let mask = id(s.execute("object.clippingMask.make", &json!({"ids": [art.0, clip.0]})).unwrap());
    s.edit("Clipping type", |d, _| {
        if let Some(live) = live {
            let mut n = d.remove(live)?;
            Arc::make_mut(&mut n).set_clipping_path(true);
            d.clipping_replacements.push((clip, live));
            *d.node_mut(mask).unwrap().children_mut().unwrap().last_mut().unwrap() = n;
        }
        let Some(NodeKind::Text(t)) = d.node_mut(text).map(|n| &mut n.kind) else { panic!("type") };
        change(t);
        t.cached_bounds = None;
        Ok(())
    })
    .unwrap();
    (s, mask)
}

/// The clipping path of clip group `mask`.
fn clip_of(d: &Document, mask: NodeId) -> Arc<Node> {
    d.node(mask).unwrap().clipping_path().unwrap().clone()
}

/// The clip group `mask` of `d` as a clipping layer, its art in a sublayer and a ruler guide above
/// it: the guide's id.
pub(crate) fn as_clipping_layer(d: &mut Document, mask: NodeId) -> NodeId {
    let guide = Node::new(d.alloc_id(), NodeKind::RulerGuide { vertical: true, pos: 10.0, angle: 0.0, artboard: None });
    let id = guide.id;
    let clip = clip_of(d, mask);
    let mut members = d.node(mask).unwrap().children().unwrap().to_vec();
    members.retain(|n| n.id != clip.id);
    let mut sublayer = Node::layer(d.alloc_id(), "Art", vectorcraft_doc::LayerColor::Preset(1));
    *sublayer.children_mut().unwrap() = members;
    let layer = Arc::make_mut(&mut d.layers[0]);
    *layer.children_mut().unwrap() = vec![Arc::new(sublayer), clip, Arc::new(guide)];
    layer.set_clips(true);
    id
}

/// The part of `d` the fixtures draw in, over white at 1 px per point.
pub(crate) fn picture(d: &Document) -> Rendered {
    Renderer::new().render_region(d, Rect::new(380.0, 230.0, 720.0, 520.0), 1.0, true)
}

/// `Err` names `what` when `a` and `b` show different art: more than a few pixels differ by more
/// than a fourth of the range, as the antialiased edges of an outlined stroke do from the stroke's.
pub(crate) fn same_look(what: &str, a: &Rendered, b: &Rendered) -> std::result::Result<(), String> {
    assert_eq!((a.width, a.height), (b.width, b.height));
    let pixels = a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0);
    let off = pixels.filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > 64)).count();
    if off <= 16 { Ok(()) } else { Err(format!("{what}: {off} pixels")) }
}

/// `n` holds no type.
pub(crate) fn outlined(n: &Node) -> bool {
    let mut text = false;
    n.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    !text
}

/// Give the clip group `mask` of `d` an overprinting fill and stroke of its own.
pub(crate) fn paint_group(d: &mut Document, mask: NodeId) {
    let paint = |hex| Paint::solid(Color::from_hex(hex).unwrap());
    let mut own = vectorcraft_doc::Appearance::basic(paint("#00ffff"), paint("#804000"), 20.0);
    own.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
    d.node_mut(mask).unwrap().appearance = own.into();
}
