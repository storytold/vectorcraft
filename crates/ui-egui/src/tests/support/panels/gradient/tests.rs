// ---------- framework fixture ----------

/// A selected rectangle filled with `fill` (`paint.setFill` params).
fn app(fill: Value) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
    app.run("paint.setFill", fill).unwrap();
    app
}

/// The Gradient panel in a framework fixture over one app: the trials drive it through its
/// controls' accessible names and read the app. Each `app()` borrow ends before the next drive.
struct Rig {
    app: Rc<RefCell<VectorcraftApp>>,
    fixture: Fixture,
}

impl Rig {
    /// Whether the control named `label` is disabled.
    fn disabled(&self, label: &str) -> bool {
        self.fixture.tree().is_disabled_key(self.target(label).node)
    }

    /// The panel alone.
    fn new(app: VectorcraftApp) -> Self {
        Self::with(app, show)
    }

    /// `draw` (the panel, or the panel with others) over `app`.
    fn with(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Self {
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| draw(&mut shown.borrow_mut(), ui));
        fixture.room(vec2(320.0, 1200.0)).settle();
        Rig { app, fixture }
    }

    fn app(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// The control named `label`.
    fn target(&self, label: &str) -> Target {
        self.fixture.by_label(label).unwrap_or_else(|| panic!("no `{label}` in the panel"))
    }

    /// Where the control named `label` is.
    fn at(&self, label: &str) -> Pos2 {
        self.target(label).center()
    }

    /// The number the field named `label` shows.
    fn number(&self, label: &str) -> Option<f64> {
        self.fixture.tree().numeric_of(self.target(label).node).and_then(|n| n.value)
    }

    /// Click the control named `label`.
    fn click(&mut self, label: &str) {
        let target = self.target(label);
        self.fixture.click(&target).settle();
    }

    /// Type `text` over the text of the field named `label` and commit it with Enter.
    fn type_into(&mut self, label: &str, text: &str) {
        let field = self.target(label);
        self.fixture.click(&field).key(Key::A, Modifiers::COMMAND).type_text(text).key(Key::Enter, Modifiers::NONE).settle();
    }

    /// Drag from `from` and release at `to`.
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.fixture.drag_at(from, to - from).settle();
    }
}

fn fill(app: &VectorcraftApp) -> GradientPaint {
    match crate::panels::current_paints(app).0 {
        Paint::Gradient(g) => *g,
        p => panic!("expected a gradient fill, got {p:?}"),
    }
}

fn hexes(app: &VectorcraftApp) -> Vec<String> {
    fill(app).gradient.stops.iter().map(|s| s.color.to_hex()).collect()
}

/// White, three grays and black: stops at 0, 40, 50, 60 and 100 %.
fn five_stops() -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#c0c0c0"},
        {"offset": 0.5, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ])
}

/// White, two grays and black: stops at 0, 40, 60 and 100 %.
fn four_stops() -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.4, "color": "#808080"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 1, "color": "#000000"},
    ])
}

/// The fill's stops as (percent, hex) pairs, and the selected stop.
fn stops_and_selection(app: &VectorcraftApp) -> (Vec<(f64, String)>, Option<usize>) {
    let stops = fill(app).gradient.stops.iter().map(|s| (percent(s.offset), s.color.to_hex())).collect();
    (stops, app.session.selected_stop())
}

/// The panel over a rectangle filled with `stops`, stop `select` selected.
fn rig_with_stop(stops: &Value, select: usize) -> Rig {
    let mut app = app(json!({"gradient": {"stops": stops}}));
    app.run("gradient.selectStop", json!({"index": select})).unwrap();
    Rig::new(app)
}

/// Two selected rectangles with ramps of their own, stop 1 selected: the first has [`four_stops`] and the second a red
/// stop, a faded green one at 20 percent, a yellow one at 50 percent and a blue one.
fn two_ramps() -> (VectorcraftApp, [NodeId; 2]) {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    let first = app.session.active().unwrap().selection.objects[0];
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    let second = app.session.active().unwrap().selection.objects[0];
    let stops = json!([
        {"offset": 0, "color": "#ff0000"},
        {"offset": 0.2, "color": "#00ff00", "opacity": 0.75},
        {"offset": 0.5, "color": "#ffff00"},
        {"offset": 1, "color": "#0000ff"},
    ]);
    app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
    app.run("select.set", json!({"ids": [first.0, second.0]})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    (app, [first, second])
}

/// The stops of the gradient fills of `ids`.
fn ramps_of(app: &VectorcraftApp, ids: [NodeId; 2]) -> [Vec<GradientStop>; 2] {
    let doc = &app.session.doc().unwrap().doc;
    ids.map(|id| match doc.node(id).unwrap().appearance.fill_paint() {
        Paint::Gradient(g) => g.gradient.stops.clone(),
        other => panic!("expected a gradient fill, got {other:?}"),
    })
}

/// `ramps` with stop 1 of each put at `offset`, after its other stops before that offset.
fn with_moved_stops(mut ramps: [Vec<GradientStop>; 2], offset: f32) -> [Vec<GradientStop>; 2] {
    for stops in &mut ramps {
        let stop = stops.remove(1);
        let to = stops.iter().filter(|s| s.offset < offset).count();
        stops.insert(to, GradientStop { offset, ..stop });
    }
    ramps
}

/// The Location field's events for a gesture: its begin from `from` percent and its updates to `values`.
fn location_gesture(from: f64, values: &[f64]) -> EditEvents<Option<f64>> {
    let id = GestureId::default();
    let mut events = EditEvents::new();
    events.push(EditEvent::begin(id, Mixed::Same(Some(from)), "Location".into(), None));
    for v in values {
        events.push(EditEvent::update(id, Some(*v)));
    }
    events
}

/// Releases a Location scrub of stop 1 to 80% inside another edit's preview, and returns the app and the stops from
/// before that preview.
fn released_into_a_joined_preview() -> (VectorcraftApp, Vec<GradientStop>) {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.run("swatch.new", json!({"name": "Ink", "color": "#ff0000", "global": true})).unwrap();
    app.run("gradient.selectStop", json!({"index": 1})).unwrap();
    let before = fill(&app).gradient.stops;
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": four_stops()})).unwrap();
    apply_location(&mut app, &location_gesture(40.0, &[70.0]), true);
    let mut end = EditEvents::new();
    end.push(EditEvent::commit(GestureId::default(), Mixed::Same(Some(40.0)), Some(80.0)));
    apply_location(&mut app, &end, true);
    (app, before)
}

/// Stops of [`four_stops`] after a Location scrub to 80 percent, with the moved #808080 stop recolored.
fn moved_and_recolored() -> Value {
    json!([
        {"offset": 0, "color": "#ffffff"},
        {"offset": 0.6, "color": "#404040"},
        {"offset": 0.8, "color": "#ff0000"},
        {"offset": 1, "color": "#000000"},
    ])
}

/// Joins another edit's preview showing `preview`, selects stop `select`, scrubs it to 80 percent, previews `lost` so its
/// stop is lost, and cancels the scrub; returns the app with the joined preview still open.
fn lost_in_a_joined_preview(preview: Value, select: usize, lost: Value) -> VectorcraftApp {
    let mut app = app(json!({"gradient": {"stops": four_stops()}}));
    app.begin_interaction("Other edit").unwrap();
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": preview})).unwrap();
    app.run("gradient.selectStop", json!({"index": select})).unwrap();
    let from = percent(fill(&app).gradient.stops[select].offset);
    apply_location(&mut app, &location_gesture(from, &[80.0]), true);
    app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": lost})).unwrap();
    let mut cancel = EditEvents::new();
    cancel.push(EditEvent::cancel(GestureId::default(), CancelReason::Escape, None));
    apply_location(&mut app, &cancel, true);
    assert_eq!(app.session.selected_stop(), None, "the lost stop is no longer selected");
    app
}

/// `app` with a CMYK document whose gradient fill keeps the RGB colors of `stops`.
fn cmyk_app_with_rgb_stops(stops: &Value) -> VectorcraftApp {
    let mut app = app(json!({"gradient": {}}));
    app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": stops}, "keepModel": true})).unwrap();
    app
}
