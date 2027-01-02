//! The panel harness: one panel drawn in the framework `Fixture`, its controls found by accessible name.
//!
//! Each frame takes the app's frame input as the hosts give it ([`VectorcraftApp::frame_input`]): the commands the
//! frames before fired run first, and the runtime gets the app's command catalog, states and host, so a control bound
//! to a command shows the command's label and a click here reaches the app as it does in production.

use std::{
    cell::{RefCell, RefMut},
    collections::HashMap,
    rc::Rc,
};

use craft::behavior::{PartKey, PartRef};
use craft::ui::contract::Role;
use craft::ui::layout::measure_slot;
use craft::ui::runtime::{frame::take_output, measure};
use craft::ui::testing::pointer::{moved, part_rect_of_node};
use craft::ui::testing::{Fixture, Target};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Ui, Vec2, pos2, vec2};
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};

use crate::VectorcraftApp;

/// How many of the panel's filled rectangles and gradient meshes show `color`, a mesh at one of its vertices at least.
pub fn previews_of(panel: &mut Panel, color: Color) -> usize {
    let [r, g, b, _] = color.to_rgba8(1.0);
    let color = egui::Color32::from_rgb(r, g, b);
    let (shapes, _) = panel.paint_at(1.0);
    let shows = |shape: &&egui::Shape| match shape {
        egui::Shape::Rect(rect) => rect.fill == color,
        egui::Shape::Mesh(mesh) => mesh.vertices.iter().any(|v| v.color == color),
        _ => false,
    };
    shapes.iter().filter(shows).count()
}

/// One frame of `panel`: how many times it draws a texture with a name starting with `name`, and how many times one of
/// any name that is already freed.
pub fn drawn_pictures(panel: &mut Panel, name: &str) -> (usize, usize) {
    vectorcraft_ui_dialogs::graphics::begin_frame();
    let shapes = panel.clipped_shapes();
    let textures = panel.ctx().tex_manager();
    let textures = textures.read();
    let (mut named, mut freed) = (0, 0);
    for (_, shape) in &shapes {
        // The default texture is the font atlas.
        let egui::Shape::Mesh(mesh) = shape else { continue };
        if mesh.texture_id == egui::TextureId::default() {
            continue;
        }
        match textures.meta(mesh.texture_id) {
            Some(meta) => named += usize::from(meta.name.starts_with(name)),
            None => freed += 1,
        }
    }
    (named, freed)
}

/// The "?" marks among `shapes`, each with the room inside the innermost outline around it: a well's inside, or the
/// open middle of a ring. In the order fill, stroke for a pair or a row of chips: from the top left to the bottom right.
pub fn mixed_marks(shapes: &[egui::Shape]) -> Vec<(Rect, Rect)> {
    let opening = |mark: Rect| {
        let outlines = shapes.iter().filter_map(|shape| match shape {
            egui::Shape::Rect(r) if r.stroke.width > 0.0 && r.stroke.color.a() > 0 => Some(r),
            _ => None,
        });
        // A mark can be beside the middle of its well: the well behind shows it where the one in front leaves room.
        let around = outlines.filter(|r| r.rect.expand(1.0).contains_rect(mark)).map(|r| r.rect.shrink(r.stroke.width));
        around.min_by(|a, b| a.height().total_cmp(&b.height())).expect("a mark is inside an outlined well")
    };
    let mut marks: Vec<_> = shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if text.galley.text() == "?" => Some(text.galley.mesh_bounds.translate(text.pos.to_vec2())),
            _ => None,
        })
        .map(|mark| (mark, opening(mark)))
        .collect();
    marks.sort_by(|(a, _), (b, _)| (a.center().x + a.center().y).total_cmp(&(b.center().x + b.center().y)));
    marks
}

/// Asserts that `shapes` show a mixed Fill and a mixed Stroke, each a "?", and that the stroke's is in the open middle
/// of a ring, which leaves it less room than the fill's filled well.
pub fn assert_mixed_fill_and_ring(shapes: &[egui::Shape], case: &str) {
    let marks = mixed_marks(shapes);
    let [(_, fill), (question, stroke)] = marks[..] else { panic!("{case}: a \"?\" for the fill and one for the stroke: {marks:?}") };
    assert!(stroke.height() < 0.7 * fill.height(), "{case}: the stroke keeps its ring: {stroke:?} beside {fill:?}");
    assert!(stroke.expand(1.0).contains_rect(question), "{case}: the \"?\" {question:?} is in the open middle {stroke:?}");
}

/// Asserts that `shapes` show one "?", the Stroke's: it has the room of the stroke's in `both`, the shapes of the same
/// wells with a mixed Fill and a mixed Stroke ([`assert_mixed_fill_and_ring`]), and not that of the fill's.
pub fn assert_only_the_stroke_mixed(shapes: &[egui::Shape], both: &[egui::Shape], case: &str) {
    let (marks, both) = (mixed_marks(shapes), mixed_marks(both));
    let ([(_, room)], [_, (_, stroke)]) = (&marks[..], &both[..]) else { panic!("{case}: one \"?\" beside two: {marks:?}, {both:?}") };
    assert!((room.height() - stroke.height()).abs() < 0.5, "{case}: the \"?\" is the stroke's, in {stroke:?}: {room:?}");
}

/// The orange that [`duotone`]'s gradient starts from. Its channels are whole 8-bit values, which a preview's mesh keeps.
const WARM: Color = Color::Rgb { r: 1.0, g: 0.2, b: 0.0 };

/// Two spot inks, the orange "Warm" and the black "Ink", and the gradient swatch `name` from the first to the second.
pub fn duotone(name: &str) -> [Swatch; 3] {
    let ink = |name: &str, color| Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true };
    let stop = |at, name: &str, color| GradientStop { swatch: Some(name.into()), ..GradientStop::new(at, color) };
    let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0, "Warm", WARM), stop(1.0, "Ink", Color::BLACK)]);
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    [ink("Warm", WARM), ink("Ink", Color::BLACK), Swatch { name: name.into(), paint, global: false, spot: false }]
}

/// Whether each [`duotone`] gradient the panel draws shows its two inks printed over each other. Neither end nor an even
/// mix of them has any blue; where half of each ink covers the page, a quarter of the blue light is left.
pub fn duotones_overprint(panel: &mut Panel) -> Vec<bool> {
    let [r, g, b, _] = WARM.to_rgba8(1.0);
    let warm = egui::Color32::from_rgb(r, g, b);
    let (shapes, _) = panel.paint_at(1.0);
    // A mesh in the orange alone, as a color swatch could draw, is no gradient.
    let gradient = |mesh: &egui::Mesh| mesh.vertices.iter().any(|v| v.color == warm) && mesh.vertices.iter().any(|v| v.color != warm);
    let overprints = |shape: &egui::Shape| match shape {
        egui::Shape::Mesh(mesh) if gradient(mesh) => Some(mesh.vertices.iter().any(|v| v.color.b() >= 32)),
        _ => None,
    };
    shapes.iter().filter_map(overprints).collect()
}

/// Opens an sRGB drawing in front of the one drawing of `app`, whose RGB profile is another one. Gives what `stored`, a
/// color of the drawing now behind, shows as through that drawing's profile and through the front one's.
///
/// Activating a drawing changes the process's color settings: the caller runs in a process of its own
/// ([`crate::testing::in_own_process`]).
pub fn behind_an_srgb_drawing(app: &mut VectorcraftApp, stored: Color) -> [Color; 2] {
    use vectorcraft_color::cms;

    let own = stored.to_hex();
    app.run("file.new", json!({"width": 100, "height": 100, "colorMode": "rgb"})).unwrap();
    app.run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    assert_eq!(app.session.documents().len(), 2);
    let front = stored.to_hex();
    assert_ne!(own, front, "the two profiles show {stored:?} differently");
    [own, front].map(|hex| Color::from_hex(&hex).unwrap())
}

/// Whether a hex field of the panel shows `color`.
pub fn shows_hex(panel: &Panel, color: Color) -> bool {
    let hex = color.to_hex();
    panel.shows_value_with(|value| value.trim_start_matches('#').eq_ignore_ascii_case(hex.trim_start_matches('#')))
}

/// `previews` previews of the panel show `stored`, an out-of-gamut color of its CMYK document, as its nearest CMYK
/// reproduction, and none shows it as stored. Returns that reproduction.
pub fn assert_shown_printable(panel: &mut Panel, stored: Color, previews: usize) -> Color {
    let printable = crate::panels::color::indicator_color(&panel.app(), stored);
    assert_ne!(printable.to_hex(), stored.to_hex(), "{stored:?} is outside the CMYK gamut");
    assert_eq!(previews_of(panel, printable), previews, "previews of {stored:?} as its nearest CMYK color");
    assert_eq!(previews_of(panel, stored), 0, "previews of {stored:?} as stored");
    printable
}

/// Drags the thumb of the open Opacity slider named `name` between whole percents and then past the end of the track,
/// and keeps the button down. `opacity` follows each move in whole percents and is 1 at the end.
pub fn assert_opacity_slides(panel: &mut Panel, name: &str, opacity: impl Fn(&Panel) -> f32) {
    let track = panel.rect_role(name, Role::SLIDER);
    let at = |share: f32| pos2(track.left() + track.width() * share, track.center().y);
    panel.drag_hold_between(track.center(), at(0.2));
    let mut last = 0.0;
    for share in [0.3127, 0.4561, 0.7219, 2.0] {
        panel.frame_with(vec![moved(at(share))]);
        // A popover's edits reach the document in the next frame.
        panel.frame();
        let percent = opacity(panel) * 100.0;
        assert!(percent > last && (percent - percent.round()).abs() < 1e-3, "{name}: {percent}% after {last}%, at {share} of the track");
        last = percent;
    }
    assert_eq!(last, 100.0, "{name}: past the end of the track");
}

/// Drags from the arrow of the Opacity field named `name`, whose slider is closed, past the end of its range and keeps
/// the button down. `opacity` follows each move in whole percents, also where the pointer is half a point further, and
/// is 1 at the end.
pub fn assert_opacity_follows_its_arrow(panel: &mut Panel, name: &str, opacity: impl Fn(&Panel) -> f32) {
    let arrow = panel.part_rect_role(name, Role::SPIN_BUTTON, PartKey::new("slider")).expect("the field shows its arrow").center();
    let mut last = opacity(panel) * 100.0;
    panel.drag_hold_between(arrow, arrow + vec2(4.0, 0.0));
    for x in [7.5, 9.5, 14.913, 22.131, 9000.0] {
        panel.frame_with(vec![moved(arrow + vec2(x, 0.0))]);
        // An edit reaches the document after the frame that made it.
        panel.frame();
        let percent = opacity(panel) * 100.0;
        assert!(percent > last && (percent - percent.round()).abs() < 1e-3, "{name}: {percent}% after {last}%, {x} points from the arrow");
        last = percent;
    }
    assert_eq!(last, 100.0, "{name}: past the end of the range");
}

/// The room every panel is drawn in: narrow like a docked panel, tall enough for its last section.
pub const ROOM: Vec2 = vec2(300.0, 1600.0);

/// The roles of controls, which [`Panel::unannounced`] expects a name on even while they are disabled and declare no
/// action.
const CONTROLS: &[Role] = &[
    Role::BUTTON,
    Role::CHECK_BOX,
    Role::RADIO_BUTTON,
    Role::SWITCH,
    Role::LINK,
    Role::SLIDER,
    Role::SPIN_BUTTON,
    Role::TEXT_INPUT,
    Role::MULTILINE_TEXT_INPUT,
    Role::COMBO_BOX,
    Role::COLOR_WELL,
    Role::SCROLL_BAR,
    Role::TAB,
    Role::LIST_BOX_OPTION,
    Role::MENU_ITEM,
    Role::MENU_ITEM_CHECK_BOX,
    Role::MENU_ITEM_RADIO,
    Role::TREE_ITEM,
];

/// The roles of controls that hold a value, which [`Panel::unannounced`] expects them to report.
const VALUED: [Role; 7] =
    [Role::SLIDER, Role::SPIN_BUTTON, Role::TEXT_INPUT, Role::MULTILINE_TEXT_INPUT, Role::COMBO_BOX, Role::COLOR_WELL, Role::SCROLL_BAR];

/// One panel (or a few drawn together) over an app, driven by accessible names.
pub struct Panel {
    fixture: Fixture,
    app: Rc<RefCell<VectorcraftApp>>,
    /// The announcements the frames made since the last [`Panel::take_said`], in order.
    said: Vec<String>,
}

impl Panel {
    /// Draws `draw` over `app` and settles its first frames.
    pub fn new(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Self {
        Self::showing(app, draw)
    }

    /// [`Panel::new`] for a `draw` that holds its own values, such as the id of the panel it shows.
    pub fn showing(app: VectorcraftApp, draw: impl FnMut(&mut VectorcraftApp, &mut Ui) + 'static) -> Self {
        Self::with_paint(app, draw, false)
    }

    /// [`Panel::new`] with a measuring run of `draw` before every run that shows it, as the dock makes one when a
    /// panel's content changes. A container keeps a measure over frames that change nothing it knows of, so this
    /// measures the panel itself.
    pub fn measured(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Self {
        Self::showing(app, move |app, ui| {
            let (ctx, room) = (ui.ctx().clone(), ui.available_size());
            measure::run(&ctx, || {
                measure_slot(ui, room.x, |unseen| {
                    unseen.set_max_height(room.y);
                    draw(app, unseen);
                })
            });
            draw(app, ui);
        })
    }

    /// A panel whose frames, including its initial texture uploads, are kept for a renderer.
    pub fn recording(app: VectorcraftApp, draw: fn(&mut VectorcraftApp, &mut Ui)) -> Self {
        Self::with_paint(app, draw, true)
    }

    fn with_paint(app: VectorcraftApp, mut draw: impl FnMut(&mut VectorcraftApp, &mut Ui) + 'static, record: bool) -> Self {
        let app = Rc::new(RefCell::new(app));
        let shown = Rc::clone(&app);
        let mut fixture = Fixture::new(move |ui| draw(&mut shown.borrow_mut(), ui));
        fixture.room(ROOM);
        if record {
            fixture.record_paint();
        }
        // A host the test installed on the app's window (a scripted file service) goes with it to the fixture's.
        if let Some(host) = app.borrow().ui_ctx.as_ref().and_then(craft::host::Host::try_of_ctx) {
            craft::host::Host::clone(&host).install(fixture.ctx());
        }
        // The fixture's context is the app's window, as a host's is.
        app.borrow_mut().ui_ctx = Some(fixture.ctx().clone());
        let mut panel = Panel { fixture, app, said: Vec::new() };
        panel.frame();
        panel.frame();
        panel
    }

    /// The app. Drop the borrow before the next driver call: the panel borrows the app to draw.
    pub fn app(&self) -> RefMut<'_, VectorcraftApp> {
        self.app.borrow_mut()
    }

    /// The cursor the latest frame asked the platform for.
    pub fn cursor(&self) -> egui::CursorIcon {
        self.fixture.cursor_icon()
    }

    /// The egui context of the fixture.
    pub fn ctx(&self) -> &egui::Context {
        self.fixture.ctx()
    }

    /// Whether the completed frame or later work asked to draw another frame.
    pub fn next_frame_asked(&self) -> bool {
        self.fixture.next_frame_asked() || self.fixture.repaint_requested()
    }

    /// One frame with no input.
    pub fn frame(&mut self) {
        self.frame_with(Vec::new());
    }

    /// One frame with `events`, its input taken from the app first.
    pub fn frame_with(&mut self, events: Vec<Event>) {
        self.take_input();
        crate::panels::properties::note_routed_text_input(self.fixture.ctx(), egui::ViewportId::ROOT, &events);
        self.fixture.frame(events);
        self.take_input();
    }

    /// The app's frame input for the next frame, given as the hosts give it: the commands the frames since the last
    /// call fired run first.
    fn take_input(&mut self) {
        let mut out = take_output(self.fixture.ctx());
        self.said.append(&mut out.announcements);
        let input = self.app.borrow_mut().frame_input(out);
        self.fixture.root(input.root).commands(input.commands);
        if let Some(host) = input.host {
            self.fixture.host(host);
        }
    }

    /// What a driver call ends with: the fired commands run, and a frame shows their effect.
    fn after(&mut self) {
        self.frame();
    }

    /// The names the latest frame shows.
    pub fn names(&self) -> Vec<String> {
        let tree = self.fixture.tree();
        tree.keys().into_iter().filter_map(|key| tree.name_of(key)).map(str::to_owned).collect()
    }

    /// What screen readers read in the latest frame, in reading order: each node's depth, role and name.
    pub fn read_out(&self) -> Vec<String> {
        fn walk(tree: &craft::ui::testing::access::AccessTree, key: craft::ui::testing::access::NodeKey, depth: usize, out: &mut Vec<String>) {
            for child in tree.seen_children_of(key) {
                out.push(format!("{depth} {:?} {}", tree.role_of(child), tree.name_of(child).unwrap_or_default()));
                walk(tree, child, depth + 1, out);
            }
        }
        let tree = self.fixture.tree();
        let mut out = Vec::new();
        if let Some(root) = tree.root_key() {
            walk(tree, root, 0, &mut out);
        }
        out
    }

    /// The control named `name` in the latest frame.
    fn look(&self, name: &str) -> Target {
        self.fixture.by_label(name).unwrap_or_else(|| panic!("no {name:?} in {:?}", self.names()))
    }

    /// A fresh frame, then the control named `name`.
    fn find(&mut self, name: &str) -> Target {
        self.frame();
        self.look(name)
    }

    /// The fixture's window in the latest frame: the room, or 800 by 600 points where the room is smaller. Dialogs and
    /// menus open anywhere in it; the panel is laid out in the room.
    fn window(&self) -> Rect {
        self.ctx().content_rect()
    }

    /// `target`, the control named `name`, once its center is in the window: a pointer aimed at a center outside the
    /// window reaches no control.
    fn aim(&self, name: &str, target: Target) -> Target {
        let window = self.window();
        assert!(
            window.contains(target.center()),
            "{name:?} at {:?} has its center outside the window {window:?}, so a pointer aimed at it reaches no control",
            target.rect
        );
        target
    }

    /// [`Panel::find`], then [`Panel::aim`].
    fn find_aimed(&mut self, name: &str) -> Target {
        let target = self.find(name);
        self.aim(name, target)
    }

    /// Moves the pointer over `name` without pressing a button.
    pub fn hover(&mut self, name: &str) {
        let at = self.find_aimed(name).center();
        self.frame_with(vec![Event::PointerMoved(at)]);
    }

    /// Clicks the control named `name`.
    pub fn click(&mut self, name: &str) {
        let target = self.find_aimed(name);
        self.fixture.click(&target);
        self.after();
    }

    /// Clicks the control named `name` with input the control channel injects, as an agent's click is.
    pub fn click_injected(&mut self, name: &str) {
        let at = self.find_aimed(name).center();
        let window = craft::ui::runtime::windows::WindowHost::of(self.fixture.ctx());
        window.inject_click(egui::ViewportId::ROOT, at, craft::behavior::PointerButton::Primary, 1, Default::default(), false);
        self.fixture.run_injected();
        self.after();
    }

    /// The item named `name` of the open menu in the latest frame, where a control of the panel may have the same name.
    /// A row whose command has a checked state is a check box or radio item, checked or not. A picker's list
    /// (`ComboBox`, `Select`) shows its rows as list box options, so those are taken as menu items too.
    fn menu_item(&self, name: &str) -> Target {
        let tree = self.fixture.tree();
        let item = [Role::MENU_ITEM, Role::MENU_ITEM_CHECK_BOX, Role::MENU_ITEM_RADIO, Role::LIST_BOX_OPTION]
            .into_iter()
            .flat_map(|role| self.fixture.by_role(role))
            .find(|t| tree.name_of(t.node) == Some(name));
        item.unwrap_or_else(|| panic!("no menu item {name:?} in {:?}", self.names()))
    }

    /// Clicks the item named `name` of the open menu ([`Panel::menu_item`]).
    pub fn click_menu_item(&mut self, name: &str) {
        let item = self.aim(name, self.menu_item(name));
        self.fixture.click(&item);
        self.after();
    }

    /// Narrows the room until the tab named `name` has no room in its strip, then picks it in the strip's More tabs menu.
    pub fn pick_hidden_tab(&mut self, name: &str) {
        for step in (1_u8..=15).rev() {
            self.room(vec2(f32::from(step) * 20.0, ROOM.y)).frame();
            self.frame();
            if !self.shows_role(name, Role::TAB) {
                break;
            }
        }
        assert!(!self.shows_role(name, Role::TAB), "no room is too narrow for the tab {name:?}");
        self.click("More tabs");
        self.frame();
        self.click_menu_item(name);
        // The menu closes.
        self.advance(1.0);
        self.frame();
    }

    /// The center of the item named `name` of the open menu ([`Panel::menu_item`]).
    pub fn menu_item_center(&self, name: &str) -> Pos2 {
        self.aim(name, self.menu_item(name)).center()
    }

    /// Whether the item named `name` of the open menu ([`Panel::menu_item`]) takes input.
    pub fn menu_item_enabled(&self, name: &str) -> bool {
        !self.fixture.tree().is_disabled_key(self.menu_item(name).node)
    }

    /// The shortcut of the named item in the open menu.
    pub fn menu_item_shortcut(&self, name: &str) -> Option<String> {
        self.fixture.tree().shortcut_of(self.menu_item(name).node).map(str::to_owned)
    }

    /// Clicks the control of `role` named `name`, where nodes of other roles share the name (a section's region,
    /// heading and disclosure button).
    pub fn click_role(&mut self, name: &str, role: craft::ui::contract::Role) {
        self.click_role_with(name, role, Modifiers::NONE);
    }

    /// [`Panel::click_role`] with `mods` held.
    pub fn click_role_with(&mut self, name: &str, role: craft::ui::contract::Role, mods: Modifiers) {
        self.frame();
        let target = self.aim(name, self.look_role(name, role));
        self.fixture.hold(mods).click(&target).hold(Modifiers::NONE);
        self.after();
    }

    /// [`Panel::click_role`] on the zero-based `index`th control of `role` named `name`, where controls of one role share
    /// the name (an In and an Out handle's Length).
    pub fn click_role_nth(&mut self, name: &str, role: craft::ui::contract::Role, index: usize) {
        self.frame();
        let target = {
            let tree = self.fixture.tree();
            self.fixture.by_role(role).into_iter().filter(|t| tree.name_of(t.node) == Some(name)).nth(index)
        };
        let target = target.unwrap_or_else(|| panic!("no {role:?} named {name:?} at {index} in {:?}", self.names()));
        let target = self.aim(name, target);
        self.fixture.click(&target);
        self.after();
    }

    /// The control of `role` named `name` in the latest frame, where nodes of other roles share the name.
    fn look_role(&self, name: &str, role: craft::ui::contract::Role) -> Target {
        let tree = self.fixture.tree();
        let target = self.fixture.by_role(role).into_iter().find(|t| tree.name_of(t.node) == Some(name));
        target.unwrap_or_else(|| panic!("no {role:?} named {name:?} in {:?}", self.names()))
    }

    /// Gives the control named `name` the keyboard focus, as a screen reader's Focus action does.
    pub fn focus(&mut self, name: &str) {
        let target = self.find(name);
        self.fixture.access(craft::ui::testing::focus::AccessActionKind::Focus, &target);
        self.after();
    }

    /// [`Panel::focus`] on the control of `role` named `name`, where nodes of other roles share the name (a section's
    /// region and its disclosure button).
    pub fn focus_role(&mut self, name: &str, role: Role) {
        self.frame();
        let target = self.look_role(name, role);
        self.fixture.access(craft::ui::testing::focus::AccessActionKind::Focus, &target);
        self.after();
    }

    /// Clicks the control named `name` with `mods` held.
    pub fn click_with(&mut self, name: &str, mods: Modifiers) {
        let target = self.find_aimed(name);
        self.fixture.hold(mods).click(&target).hold(Modifiers::NONE);
        self.after();
    }

    /// Clicks at `pos`, where no control needs to be.
    pub fn click_at(&mut self, pos: Pos2) {
        self.click_at_with(pos, Modifiers::NONE);
    }

    /// Clicks at `pos` with `mods` held, where no control needs to be (a row's room past its link).
    pub fn click_at_with(&mut self, pos: Pos2, mods: Modifiers) {
        self.fixture.hold(mods).click_at(pos).hold(Modifiers::NONE);
        self.after();
    }

    /// Clicks at `pos` with the keys `pressed` held at the press and `released` at the release.
    pub fn click_at_changing(&mut self, pos: Pos2, pressed: Modifiers, released: Modifiers) {
        let button = |pressed, modifiers| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
        self.fixture.hold(pressed);
        self.frame_with(vec![Event::PointerMoved(pos)]);
        self.frame_with(vec![button(true, pressed)]);
        self.fixture.hold(released);
        self.frame_with(vec![button(false, released)]);
        self.fixture.hold(Modifiers::NONE);
        self.after();
    }

    /// Presses at `pos` in the next frame without a preceding hover frame and keeps the button down until [`Panel::release`].
    pub fn press_at_next_frame(&mut self, pos: Pos2) {
        self.frame_with(vec![
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ]);
    }

    /// Clicks at `pos` with a primary press and release in the next frame, without a preceding hover frame.
    pub fn click_at_next_frame(&mut self, pos: Pos2) {
        self.frame_with(vec![
            Event::PointerMoved(pos),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ]);
    }

    /// Presses on the control named `name` and keeps the button down until [`Panel::release`].
    pub fn press(&mut self, name: &str) {
        let target = self.find_aimed(name);
        self.fixture.press(&target);
        self.after();
    }

    /// [`Panel::drag_hold`] on the control named `name` whose role is `role`, where controls of other roles share
    /// the name (a slider beside its number box).
    pub fn drag_hold_role(&mut self, name: &str, role: craft::ui::contract::Role, by: Vec2) {
        self.frame();
        let from = self.aim(name, self.look_role(name, role)).center();
        self.drag_hold_between(from, from + by);
    }

    /// Drags from `from` to `to`, keeping the button down for another input before release.
    pub fn drag_hold_between(&mut self, from: Pos2, to: Pos2) {
        self.fixture.drag_hold_at(from, to - from);
        self.after();
    }

    /// Releases the button a [`Panel::press`] held, where the pointer is.
    pub fn release(&mut self) {
        let at = self.fixture.ctx().input(|i| i.pointer.latest_pos()).unwrap_or_default();
        self.fixture.release_at(at);
        self.after();
    }

    /// Clicks the field named `name`, replaces its text with `text` and presses Enter.
    pub fn type_into(&mut self, name: &str, text: &str) {
        self.type_into_with(name, text, Modifiers::NONE);
    }

    /// [`Panel::type_into`] with `mods` held for the Enter.
    pub fn type_into_with(&mut self, name: &str, text: &str, mods: Modifiers) {
        let target = self.find_typed(name);
        self.fixture.click(&target).key(Key::A, Modifiers::COMMAND).type_text(text).key(Key::Enter, mods);
        self.after();
    }

    /// A fresh frame, then the field named `name` that takes typing. An inline slider field shows its slider before its
    /// number field and gives both its name, so the number field is looked for first.
    fn find_typed(&mut self, name: &str) -> Target {
        self.frame();
        let tree = self.fixture.tree();
        let typed = [Role::SPIN_BUTTON, Role::TEXT_INPUT]
            .into_iter()
            .flat_map(|role| self.fixture.by_role(role))
            .find(|t| tree.name_of(t.node) == Some(name));
        self.aim(name, typed.unwrap_or_else(|| self.look(name)))
    }

    /// Types `text` into the focused field.
    pub fn type_text(&mut self, text: &str) {
        self.fixture.type_text(text);
        self.after();
    }

    /// A key press and release.
    pub fn key(&mut self, key: Key, mods: Modifiers) {
        self.fixture.key(key, mods);
        self.after();
    }

    /// A screen reader's action `kind` on the control of `role` named `name`.
    pub fn access_role(&mut self, name: &str, role: Role, kind: craft::ui::testing::focus::AccessActionKind) {
        self.frame();
        let target = self.look_role(name, role);
        self.take_input();
        self.fixture.access(kind, &target);
        self.after();
    }

    /// A screen reader's `ScrollIntoView` on the control named `name`: the scroll areas that hold it scroll it into view.
    pub fn reveal(&mut self, name: &str) {
        self.frame();
        let target = self.look(name);
        self.take_input();
        self.fixture.access(craft::ui::testing::focus::AccessActionKind::ScrollIntoView, &target);
        self.after();
    }

    /// Whether the control named `name` offers a screen reader its context menu (AccessKit `ShowContextMenu`).
    pub fn offers_context_menu(&mut self, name: &str) -> bool {
        let target = self.find(name);
        let id = egui::accesskit::NodeId(target.node.raw());
        let tree = self.fixture.tree();
        tree.update().nodes.iter().any(|(node, n)| *node == id && n.supports_action(egui::accesskit::Action::ShowContextMenu))
    }

    /// A screen reader's `ShowContextMenu` on the control named `name`.
    pub fn show_context_menu(&mut self, name: &str) {
        let target = self.find(name);
        let request = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::ShowContextMenu,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: egui::accesskit::NodeId(target.node.raw()),
            data: None,
        };
        self.frame_with(vec![Event::AccessKitActionRequest(request)]);
        self.after();
    }

    /// A screen reader's `SetValue` carrying `text` for the control named `name`, which keeps the keyboard focus where
    /// it is.
    pub fn set_text(&mut self, name: &str, text: &str) {
        let target = self.find(name);
        let request = egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::SetValue,
            target_tree: egui::accesskit::TreeId::ROOT,
            target_node: egui::accesskit::NodeId(target.node.raw()),
            data: Some(egui::accesskit::ActionData::Value(text.into())),
        };
        self.frame_with(vec![Event::AccessKitActionRequest(request)]);
        self.after();
    }

    /// Turns the wheel by `dy` points over `at`.
    pub fn scroll_at(&mut self, at: Pos2, dy: f32) {
        self.frame_with(vec![Event::PointerMoved(at)]);
        self.frame_with(vec![craft::ui::testing::pointer::wheel(dy)]);
        self.after();
    }

    /// Clicks the number field named `name`, then turns the wheel over it by `notches`, one a frame (up positive). The
    /// wheel gesture stays open until [`Panel::end_wheel`].
    pub fn wheel_field(&mut self, name: &str, notches: i32) {
        self.click_role(name, Role::SPIN_BUTTON);
        self.wheel_on(name, notches);
    }

    /// Goes on turning the wheel over the number field named `name`, as [`Panel::wheel_field`] does, without a click.
    pub fn wheel_on(&mut self, name: &str, notches: i32) {
        let at = self.aim(name, self.look_role(name, Role::SPIN_BUTTON)).center();
        for _ in 0..notches.abs() {
            self.frame_with(vec![Event::PointerMoved(at), craft::ui::testing::pointer::wheel_lines(notches.signum() as f32)]);
        }
        self.after();
    }

    /// Lets the gap that ends a wheel gesture pass.
    pub fn end_wheel(&mut self) {
        self.advance(craft::behavior::GESTURE_GAP * 2.0);
        self.after();
        self.after();
    }

    /// Drags from the control named `from` to the one named `to`.
    pub fn drag(&mut self, from: &str, to: &str, mods: Modifiers) {
        let to = self.find_aimed(to).center();
        self.drag_to(from, to, mods);
    }

    /// Drags from the control named `from` and releases at `to`.
    pub fn drag_to(&mut self, from: &str, to: Pos2, mods: Modifiers) {
        let from = self.find_aimed(from).center();
        self.drag_between(from, to, mods);
    }

    /// Drags from `from` and releases at `to` with `mods` held, where no control needs to be at `from` (a row's room
    /// past its link).
    pub fn drag_between(&mut self, from: Pos2, to: Pos2, mods: Modifiers) {
        self.fixture.hold(mods).drag_at(from, to - from).hold(Modifiers::NONE);
        self.after();
    }

    /// Clicks the pointer-only part `part` (a row's thumbnail, a step arrow) of the control named `name`.
    pub fn click_part(&mut self, name: &str, part: impl Into<PartRef>, mods: Modifiers) {
        let (target, part) = (self.find(name), part.into());
        let rect = part_rect_of_node(self.ctx(), target.node.into(), part).unwrap_or_else(|| panic!("{name:?} has no part {part:?}"));
        let at = self.aim(&format!("{name}'s part {part:?}"), Target { node: target.node, rect }).center();
        self.fixture.hold(mods).click_at(at).hold(Modifiers::NONE);
        self.after();
    }

    /// Draws the panel in `room` from the next frame on.
    pub fn room(&mut self, room: Vec2) -> &mut Self {
        self.fixture.room(room);
        self
    }

    /// Draws the panel in a window of exactly `size` from the next frame on, smaller than 800 by 600 points too.
    pub fn exact_window(&mut self, size: Vec2) -> &mut Self {
        self.fixture.window(size);
        self
    }

    /// Two clicks on the control named `name`, close enough in time to be a double click.
    pub fn double_click(&mut self, name: &str) {
        let target = self.find_aimed(name);
        self.fixture.click(&target).click(&target);
        self.after();
    }

    /// Two clicks at `pos`, where no control needs to be, close enough in time to be a double click.
    pub fn double_click_at(&mut self, pos: Pos2) {
        self.fixture.click_at(pos).click_at(pos);
        self.after();
    }

    /// A right click on the control named `name`.
    pub fn secondary_click(&mut self, name: &str) {
        let at = self.find_aimed(name).center();
        self.secondary_click_at(at);
    }

    /// Right-clicks the zero-based control of `role`, including rows with identical names.
    pub fn secondary_click_nth(&mut self, role: craft::ui::contract::Role, index: usize) {
        self.frame();
        let at = self.aim(&format!("{role:?} at {index}"), self.look_nth(role, index)).center();
        self.secondary_click_at(at);
    }

    /// Right-clicks the control of `role` named `name`, where nodes of other roles share the name.
    pub fn secondary_click_role(&mut self, name: &str, role: craft::ui::contract::Role) {
        self.frame();
        let at = self.aim(name, self.look_role(name, role)).center();
        self.secondary_click_at(at);
    }

    fn look_nth(&self, role: craft::ui::contract::Role, index: usize) -> Target {
        self.fixture.by_role(role).into_iter().nth(index).unwrap_or_else(|| panic!("no {role:?} at {index} in {:?}", self.names()))
    }

    /// Opens the menu of the row named `row` in the list of the preset picker `field`, and the list first when it is
    /// closed.
    pub fn open_preset_menu(&mut self, field: &str, row: &str) {
        if !self.shows_role(row, Role::TREE_ITEM) {
            self.click_role(field, Role::COMBO_BOX);
        }
        self.secondary_click_role(row, Role::TREE_ITEM);
    }

    /// Renames the row named `row` in the list of the preset picker `field` to `name` through the row's menu.
    pub fn rename_preset_row(&mut self, field: &str, row: &str, name: &str) {
        self.open_preset_menu(field, row);
        self.click_menu_item("Rename…");
        self.key(Key::A, Modifiers::COMMAND);
        self.type_text(name);
        self.key(Key::Enter, Modifiers::NONE);
        self.frame();
    }

    /// Deletes the row named `row` in the list of the preset picker `field` through the row's menu.
    pub fn delete_preset_row(&mut self, field: &str, row: &str) {
        self.open_preset_menu(field, row);
        self.click_menu_item("Delete");
        self.frame();
    }

    /// Closes the open list of the preset picker that shows the row named `row`.
    pub fn close_preset_list(&mut self, row: &str) {
        if self.shows_role(row, Role::TREE_ITEM) {
            self.key(Key::Escape, Modifiers::NONE);
        }
        assert!(!self.shows_role(row, Role::TREE_ITEM), "the list with {row:?} closes");
    }

    /// Opens the name prompt of the preset row `field` for the preset picked, through the menu of its picker.
    pub fn prompt_preset_name(&mut self, field: &str) {
        self.secondary_click_role(field, Role::COMBO_BOX);
        self.click_menu_item("Rename…");
        assert!(self.shows("Name"), "the name prompt opens");
    }

    fn secondary_click_at(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        self.frame_with(vec![Event::PointerMoved(at)]);
        self.frame_with(vec![button(true)]);
        self.frame_with(vec![button(false)]);
        self.after();
    }

    /// Lets `seconds` pass.
    pub fn advance(&mut self, seconds: f64) {
        self.fixture.advance(seconds);
    }

    /// How many nodes the latest frame shows named `name`.
    pub fn count_named(&self, name: &str) -> usize {
        self.names().iter().filter(|n| *n == name).count()
    }

    /// Whether the latest frame shows a control named `name`.
    pub fn shows(&self, name: &str) -> bool {
        self.fixture.by_label(name).is_some()
    }

    /// The latest frame's status text. It joins the frame's announcements to those of the last quarter second.
    pub fn statuses(&self) -> Vec<String> {
        let tree = self.fixture.tree();
        let status = |key| (tree.role_of(key) == Some(Role::STATUS)).then(|| tree.name_of(key).unwrap_or_default().to_string());
        tree.keys().into_iter().filter_map(status).collect()
    }

    /// Whether the latest frame has a status announcement with this text.
    pub fn announces(&self, text: &str) -> bool {
        let tree = self.fixture.tree();
        tree.keys().into_iter().any(|key| tree.role_of(key) == Some(Role::STATUS) && tree.name_of(key) == Some(text))
    }

    /// The announcements the frames made since the last call, in order. An announcement counts once, in the frame
    /// that made it, however long the status node keeps its text.
    pub fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    /// Whether the latest frame shows a node of `role` named `name`, where nodes of other roles share the name.
    pub fn shows_role(&self, name: &str, role: craft::ui::contract::Role) -> bool {
        let tree = self.fixture.tree();
        self.fixture.by_role(role).into_iter().any(|t| tree.name_of(t.node) == Some(name))
    }

    /// Whether a named alert is an assertive live region in the latest accessibility tree.
    pub fn shows_assertive_alert(&self, name: &str) -> bool {
        self.fixture.tree().update().nodes.iter().any(|(_, node)| {
            node.role() == egui::accesskit::Role::Alert && node.label() == Some(name) && node.live() == Some(egui::accesskit::Live::Assertive)
        })
    }

    /// Whether a drawn node named `name` is a live region of any politeness in the latest accessibility tree. The
    /// frame's status node has no bounds, so it does not count; a notice of role status that is drawn does.
    pub fn is_live(&self, name: &str) -> bool {
        self.fixture.tree().update().nodes.iter().any(|(_, node)| node.bounds().is_some() && node.label() == Some(name) && node.live().is_some())
    }

    /// Whether some of the control named `name` can be seen in the latest frame: inside its arena's clip and inside the
    /// window.
    pub fn in_view(&self, name: &str) -> bool {
        let seen = self.fixture.visible(&self.look(name)).map(|t| t.rect.intersect(self.window()));
        seen.is_some_and(|r| r.width() >= 0.0 && r.height() >= 0.0)
    }

    /// The named control the latest frame lays out lowest, where its name finds that control: the control a reader
    /// reaches last.
    pub fn lowest(&self) -> Option<String> {
        let mut names = self.names();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .filter_map(|name| self.fixture.by_label(&name).map(|t| (name, t.rect.bottom())))
            .filter(|(_, bottom)| bottom.is_finite())
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(name, _)| name)
    }

    /// Whether the control named `name` takes input.
    pub fn enabled(&self, name: &str) -> bool {
        !self.fixture.tree().is_disabled_key(self.look(name).node)
    }

    /// Whether the control of `role` named `name` takes input, where nodes of other roles share the name (a field's
    /// caption).
    pub fn enabled_role(&self, name: &str, role: craft::ui::contract::Role) -> bool {
        !self.fixture.tree().is_disabled_key(self.look_role(name, role).node)
    }

    /// Where the control named `name` is.
    pub fn rect(&self, name: &str) -> Rect {
        self.look(name).rect
    }

    /// Where each control named `name` is, where several share the name.
    pub fn rects(&self, name: &str) -> Vec<Rect> {
        let tree = self.fixture.tree();
        let found: Vec<Rect> = tree.keys().into_iter().filter(|key| tree.name_of(*key) == Some(name)).filter_map(|key| tree.bounds_of(key)).collect();
        assert!(!found.is_empty(), "no {name:?} in {:?}", self.names());
        found
    }

    /// One frame with no input at `pixels_per_point`; the shapes it painted, nested shapes flattened, and its texture
    /// uploads, whole or in part.
    pub fn paint_at(&mut self, pixels_per_point: f32) -> (Vec<egui::Shape>, Vec<(egui::TextureId, egui::epaint::ImageDelta)>) {
        self.fixture.pixels_per_point(pixels_per_point).record_paint();
        self.take_input();
        self.fixture.frame(Vec::new());
        let Some(mut paint) = self.fixture.take_paint() else { return (Vec::new(), Vec::new()) };
        let uploads = paint.textures_delta.set.iter().flat_map(|(id, deltas)| deltas.iter().map(move |delta| (*id, delta.clone()))).collect();
        // The test reads the uploads; no renderer applies them.
        paint.textures_delta.clear();
        // Last painted first.
        let shapes = crate::testing::labels::flat_painted_shapes(&paint.shapes).into_iter().rev().collect();
        (shapes, uploads)
    }

    /// One frame with no input; the shapes it painted, nested shapes flattened, each with the clip it paints under.
    pub fn clipped_shapes(&mut self) -> Vec<(Rect, egui::Shape)> {
        self.take_input();
        self.fixture.frame_clipped_shapes()
    }

    /// The recorded frames' latest shapes and accumulated texture uploads, including partial atlas updates.
    pub fn take_paint(&mut self) -> egui::FullOutput {
        self.fixture.take_paint().expect("the panel was constructed with paint recording")
    }

    /// The runs of text the latest frame painted, with their rects.
    pub fn texts(&self) -> Vec<(String, Rect)> {
        self.fixture.texts().iter().map(|t| (t.text.clone(), t.rect)).collect()
    }

    /// The runs of text the latest frame painted cut short to fit, by their full text.
    pub fn elided_texts(&self) -> Vec<String> {
        self.fixture.texts().iter().filter(|t| t.elided).map(|t| t.text.clone()).collect()
    }

    /// Where the latest frame painted `text` as a whole run.
    pub fn painted(&self, text: &str) -> Vec<Rect> {
        self.texts().into_iter().filter(|(t, _)| t == text).map(|(_, r)| r).collect()
    }

    /// The bounds, clip rectangle and elision state of each run matching the full source `text` in the latest frame.
    pub fn painted_runs(&self, text: &str) -> Vec<(Rect, Rect, bool)> {
        self.fixture.texts().iter().filter(|t| t.text == text).map(|t| (t.rect, t.clip, t.elided)).collect()
    }

    /// The full texts of the runs the latest frame painted cut, with an ellipsis.
    pub fn cut_texts(&self) -> Vec<String> {
        self.fixture.texts().iter().filter(|t| t.elided).map(|t| t.text.clone()).collect()
    }

    /// The clip rects the latest frame painted `text` under, one for each whole run.
    pub fn painted_clips(&self, text: &str) -> Vec<Rect> {
        self.fixture.texts().iter().filter(|t| t.text == text).map(|t| t.clip).collect()
    }

    /// Whether the latest frame painted `text` cut short with an ellipsis in any of its runs.
    pub fn elided(&self, text: &str) -> bool {
        self.fixture.texts().iter().any(|t| t.text == text && t.elided)
    }

    /// Asserts that the latest frame painted each of `labels`, every run of it whole (not cut to an ellipsis) and
    /// within `width` from the left edge of the room.
    pub fn assert_whole(&self, labels: &[&str], width: f32) {
        for label in labels {
            let runs: Vec<_> = self.fixture.texts().iter().filter(|t| t.text == *label).map(|t| (t.rect, t.elided)).collect();
            assert!(!runs.is_empty(), "{label:?} is painted: {:?}", self.texts());
            assert!(runs.iter().all(|(_, elided)| !elided), "{label:?} is painted whole, not cut to an ellipsis: {runs:?}");
            assert!(runs.iter().all(|(r, _)| r.right() <= width + 0.5), "{label:?} is painted within {width} pt: {runs:?}");
        }
    }

    /// Where the control of `role` named `name` is, where nodes of other roles share the name.
    pub fn rect_role(&self, name: &str, role: craft::ui::contract::Role) -> Rect {
        self.look_role(name, role).rect
    }

    /// The bounds the platform tree gives the control of `role` named `name` in the latest frame, cut by every clip above
    /// it, or `None` when the tree has no bounds for it.
    pub fn seen_rect_role(&self, name: &str, role: craft::ui::contract::Role) -> Option<Rect> {
        self.fixture.platform_tree().bounds_of(self.look_role(name, role).node)
    }

    /// The pointer-only part of a named control of `role`, such as a side label's filled reset dot.
    pub fn part_rect_role(&self, name: &str, role: Role, part: impl Into<PartRef>) -> Option<Rect> {
        part_rect_of_node(self.ctx(), self.look_role(name, role).node.into(), part.into())
    }

    /// The node of a named control of `role`, for a shared crate's `testing` function that finds a part by it.
    pub fn node_role(&self, name: &str, role: Role) -> egui::accesskit::NodeId {
        self.look_role(name, role).node.into()
    }

    /// Where the control of `role` reporting `value` is, for an unnamed part such as a color well.
    pub fn rect_role_with_value(&self, role: Role, value: &str) -> Rect {
        self.find_role_with_value(role, value).unwrap_or_else(|| panic!("no {role:?} with value {value:?}")).rect
    }

    /// Whether the control of `role` reporting `value` has focus in the latest frame.
    pub fn focused_role_with_value(&self, role: Role, value: &str) -> bool {
        self.find_role_with_value(role, value).is_some_and(|target| self.fixture.tree().focused_key() == target.node)
    }

    fn find_role_with_value(&self, role: Role, value: &str) -> Option<Target> {
        let tree = self.fixture.tree();
        self.fixture.by_role(role).into_iter().find(|target| tree.value_of(target.node) == Some(value))
    }

    /// The value text of the control named `name`.
    pub fn value(&self, name: &str) -> Option<String> {
        self.fixture.tree().value_of(self.look(name).node).map(str::to_owned)
    }

    /// The value text of the control of `role` named `name`, where nodes of other roles share the name (a slider
    /// beside its number box).
    pub fn value_role(&self, name: &str, role: craft::ui::contract::Role) -> Option<String> {
        self.fixture.tree().value_of(self.look_role(name, role).node).map(str::to_owned)
    }

    /// The numeric value, range and step that the control of `role` named `name` reports to screen readers.
    pub fn numeric_role(&self, name: &str, role: Role) -> Option<craft::ui::contract::Numeric> {
        self.fixture.tree().numeric_of(self.look_role(name, role).node)
    }

    /// Whether a label named `name` has exactly `value`, where a field's static label may share its name and role.
    pub fn label_has_value(&self, name: &str, value: &str) -> bool {
        let tree = self.fixture.tree();
        tree.keys().into_iter().any(|key| {
            tree.role_of(key) == Some(craft::ui::contract::Role::LABEL) && tree.name_of(key) == Some(name) && tree.value_of(key) == Some(value)
        })
    }

    /// The description of the control named `name` (a list row's trailing texts).
    pub fn description(&self, name: &str) -> Option<String> {
        self.fixture.tree().description_of(self.look(name).node).map(str::to_owned)
    }

    /// The automation key (AccessKit author id) of the control named `name`.
    pub fn automation_key(&self, name: &str) -> Option<String> {
        self.fixture.tree().key_of(self.look(name).node).map(str::to_owned)
    }

    /// How many reported controls of the latest frame carry the automation key `key`.
    pub fn count_keyed(&self, key: &str) -> usize {
        self.fixture.tree().find_key(key).len()
    }

    /// The value texts of the latest frame's controls, in tree order.
    pub fn values(&self) -> Vec<String> {
        let tree = self.fixture.tree();
        tree.keys().into_iter().filter_map(|key| tree.value_of(key)).map(str::to_owned).collect()
    }

    /// Whether a control in the latest frame holds the value text `value`.
    pub fn shows_value(&self, value: &str) -> bool {
        self.shows_value_with(|shown| shown == value)
    }

    /// Whether a control in the latest frame holds a value text that `matches`.
    pub fn shows_value_with(&self, matches: impl Fn(&str) -> bool) -> bool {
        let tree = self.fixture.tree();
        tree.keys().into_iter().any(|key| tree.value_of(key).is_some_and(&matches))
    }

    /// Lists the role and rect of each control in the latest frame that a screen reader cannot announce in full.
    /// This includes controls shown to assistive technology without a name, including disabled controls, and fields,
    /// sliders, steppers, combo boxes, color wells, and scroll bars without a text or numeric value.
    pub fn unannounced(&self) -> Vec<String> {
        use craft::ui::testing::access::{is_interactive, name};
        let tree = self.fixture.tree();
        let mut found = Vec::new();
        for key in tree.keys() {
            let role = tree.role_of(key);
            let control = is_interactive(tree, key) || role.is_some_and(|role| CONTROLS.contains(&role));
            if tree.is_hidden(key) || !control {
                continue;
            }
            let rect = tree.bounds_of(key);
            let Some(name) = name(tree, key) else {
                found.push(format!("{role:?} at {rect:?} has no name"));
                continue;
            };
            let valued = role.is_some_and(|role| VALUED.contains(&role));
            if valued
                && tree.value_of(key).is_none()
                && !tree.update().nodes.iter().any(|(id, node)| id.0 == key.raw() && node.numeric_value().is_some())
            {
                found.push(format!("{role:?} {name:?} at {rect:?} has no value"));
            }
        }
        found
    }

    /// How many interactive nodes the latest frame shows to assistive technology.
    pub fn controls(&self) -> usize {
        let tree = self.fixture.tree();
        tree.keys().into_iter().filter(|key| !tree.is_hidden(*key) && craft::ui::testing::access::is_interactive(tree, *key)).count()
    }

    /// The role, name, value text and automation key of each interactive node the latest frame shows to assistive
    /// technology, sorted.
    pub fn control_list(&self) -> Vec<String> {
        let tree = self.fixture.tree();
        let shown = |key| !tree.is_hidden(key) && craft::ui::testing::access::is_interactive(tree, key);
        let described = |key| format!("{:?} {:?} {:?} {:?}", tree.role_of(key), tree.name_of(key), tree.value_of(key), tree.key_of(key));
        let mut list: Vec<String> = tree.keys().into_iter().filter(|key| shown(*key)).map(described).collect();
        list.sort();
        list
    }

    /// The role and name of the node that has the keyboard focus in the latest frame.
    pub fn focus_stop(&self) -> String {
        let tree = self.fixture.tree();
        let key = tree.focused_key();
        format!("{:?} {:?}", tree.role_of(key), tree.name_of(key))
    }

    /// The name of the node that has the keyboard focus in the latest frame: its own, or the text of the node that
    /// labels it.
    pub fn focus_name(&self) -> Option<String> {
        let tree = self.fixture.tree();
        let key = tree.focused_key();
        let label = || tree.labelled_by_key(key).into_iter().find_map(|label| tree.name_of(label).or_else(|| tree.value_of(label)));
        tree.name_of(key).or_else(label).map(str::to_owned)
    }

    /// The toggle state of the control named `name`.
    // PLAN: assumed the facade re-exports the behavior crate's `Mixed` as `craft::behavior::Mixed`.
    pub fn toggled(&self, name: &str) -> Option<craft::behavior::Mixed<bool>> {
        self.fixture.tree().toggled_of(self.look(name).node)
    }

    /// [`Panel::toggled`] for the control of `role` named `name`, where controls of other roles share the name.
    pub fn toggled_role(&self, name: &str, role: craft::ui::contract::Role) -> Option<craft::behavior::Mixed<bool>> {
        self.fixture.tree().toggled_of(self.look_role(name, role).node)
    }

    /// The selected state of the control of `role` named `name`, where nodes of other roles share the name (a list
    /// option beside its tooltip).
    pub fn selected_role(&self, name: &str, role: craft::ui::contract::Role) -> Option<bool> {
        self.fixture.tree().selected_of(self.look_role(name, role).node)
    }

    /// The kind of popup the control named `name` reports that it opens.
    pub fn popup_kind(&self, name: &str) -> Option<craft::ui::contract::PopupKind> {
        self.fixture.tree().has_popup_of(self.look(name).node)
    }

    /// Whether the control named `name` has the focus.
    pub fn focused(&self, name: &str) -> bool {
        self.fixture.tree().focused_key() == self.look(name).node
    }

    /// Whether the control of `role` named `name` has the focus, where nodes of other roles share the name.
    pub fn focused_role(&self, name: &str, role: Role) -> bool {
        self.fixture.tree().focused_key() == self.look_role(name, role).node
    }

    /// Whether the row or item named `name` reports itself selected.
    pub fn selected(&self, name: &str) -> bool {
        self.fixture.tree().selected_of(self.look(name).node).unwrap_or(false)
    }

    /// Whether the zero-based control of `role` has focus, including rows with identical names.
    pub fn focused_nth(&self, role: craft::ui::contract::Role, index: usize) -> bool {
        self.fixture.tree().focused_key() == self.look_nth(role, index).node
    }
}

/// Where [`floated`] shows a panel in the app window.
#[derive(Clone, Copy, Debug)]
pub enum Place {
    /// Docked in its column.
    Docked,
    /// Floating at x 520, this many points wide.
    Floating(f32),
}

/// A panel as one frame of the whole app window drew it.
pub struct Shown {
    /// The panel's body.
    pub body: Rect,
    /// The name and rect of every named node in the body.
    pub nodes: Vec<(String, Rect)>,
    /// The name and rect of every named button, check box, radio button, switch and image in the body, in the order
    /// of `nodes`: the kinds of control that [`Shown::cut_off`] expects at the same width in a narrow panel.
    own_width: Vec<(String, Rect)>,
    /// Each catalog string asked for, with the text the panel's language shows for it.
    names: Vec<(String, String)>,
}

impl Shown {
    /// The text the panel's language shows for `name` (a catalog string asked for).
    fn shown<'a>(&'a self, name: &'a str) -> &'a str {
        self.names.iter().find(|(asked, _)| asked == name).map_or(name, |(_, shown)| shown.as_str())
    }

    /// The rects of the nodes named `name` (a catalog string asked for).
    pub fn rects(&self, name: &str) -> Vec<Rect> {
        let shown = self.shown(name);
        let found: Vec<Rect> = self.nodes.iter().filter(|(label, _)| label == shown).map(|(_, r)| *r).collect();
        assert!(!found.is_empty(), "the panel shows no {shown:?}");
        found
    }

    /// The nodes named by each caption of `captions` (catalog strings asked for, such as `Spread:`), each with its rect:
    /// a field and its control, whose name is the caption's translation without the colon.
    pub fn captioned(&self, captions: &[&str]) -> Vec<(String, Rect)> {
        let of = |caption: &&str| {
            let name = self.shown(caption).trim_end_matches([':', '：', ' ', '\u{a0}', '\u{202f}']).to_owned();
            self.rects(&name).into_iter().map(move |r| (name.clone(), r))
        };
        captions.iter().flat_map(of).collect()
    }

    /// The nodes of `nodes` that reach past either side of the body or that a full row left less than half a point
    /// wide, each with its rect. A row lays out a control it has no room for at its own right edge, inside the body,
    /// with no width.
    pub fn past(&self, nodes: impl IntoIterator<Item = (String, Rect)>) -> Vec<String> {
        nodes.into_iter().filter(|(_, r)| self.outside(r)).map(|(name, r)| format!("{name} at {r:?}")).collect()
    }

    /// Whether `r` reaches past either side of the body or is less than half a point wide.
    fn outside(&self, r: &Rect) -> bool {
        r.left() < self.body.left() - 0.5 || r.right() > self.body.right() + 0.5 || r.width() < 0.5
    }

    /// The nodes named each of `names` (catalog strings asked for) that reach past either side of the body or that a
    /// full row left less than half a point wide, each with its rect.
    pub fn past_named(&self, names: &[&str]) -> Vec<String> {
        self.past(names.iter().flat_map(|name| self.rects(name).into_iter().map(|r| ((*name).to_owned(), r))))
    }

    /// The nodes named each of `names` that this panel cuts off, each with its rect: the nodes [`Shown::past_named`]
    /// lists, and the buttons, check boxes, radio buttons, switches and images more than half a point narrower than in
    /// `wide`, the same panel shown with room to spare. A row that runs out of room squeezes the controls at its end; a field or a list may
    /// narrow to fit, so only buttons, check boxes, radio buttons, switches and images are compared. Controls that
    /// share a name are compared narrowest with narrowest, and a name shown on a different number of them than in
    /// `wide` is listed with both counts instead of a rect.
    pub fn cut_off(&self, wide: &Shown, names: &[&str]) -> Vec<String> {
        let mut cut = self.past_named(names);
        for name in names {
            let widths = |shown: &Shown| {
                let mut rects: Vec<Rect> = shown.own_width.iter().filter(|(label, _)| label == shown.shown(name)).map(|(_, r)| *r).collect();
                rects.sort_by(|a, b| a.width().total_cmp(&b.width()));
                rects
            };
            let (here, there) = (widths(self), widths(wide));
            if here.len() != there.len() {
                cut.push(format!("{name} shown {} times, {} with room to spare", here.len(), there.len()));
                continue;
            }
            cut.extend(
                here.iter()
                    .zip(&there)
                    .filter(|(r, full)| !self.outside(r) && r.width() < full.width() - 0.5)
                    .map(|(r, full)| format!("{name} at {r:?}, {} pt wide with room to spare", full.width())),
            );
        }
        cut
    }

    /// The vertical middles of the nodes named `names`, in order.
    pub fn middles(&self, names: &[&str]) -> Vec<f32> {
        names.iter().flat_map(|name| self.rects(name)).map(|r| r.center().y).collect()
    }
}

/// Panel `panel` of `app` shown at `place` in the whole app window (1440 by 900 pt), drawn in `lang`, with the catalog
/// strings `names` as `lang` shows them. The test sets `app` up before the call. A floating panel's body is the tab
/// panel at the left edge the float asked for; a docked panel's body is the tab panel that shows every one of `names`.
pub fn floated(mut app: VectorcraftApp, panel: &str, lang: &str, place: Place, names: &[&str]) -> Shown {
    use egui::accesskit::{Node, NodeId, Role};
    const AT: f32 = 520.0;
    app.session.prefs.interface_language = lang.into();
    app.run("window.panel", json!({ "panel": panel })).unwrap();
    match place {
        Place::Docked => app.run("window.panel.dock", json!({ "panel": panel })).unwrap(),
        Place::Floating(width) => app.run("window.panel.float", json!({ "panel": panel, "x": AT, "y": 120, "width": width, "height": 700 })).unwrap(),
    };
    app.run("window.panel.activate", json!({ "panel": panel })).unwrap();
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let screen = Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0));
    let mut nodes: Vec<(NodeId, Node)> = Vec::new();
    for at in 1..=8 {
        let input = egui::RawInput { time: Some(f64::from(at) * 0.1), screen_rect: Some(screen), ..Default::default() };
        let out = crate::testing::app_frame(&mut app, &ctx, input);
        nodes = out.platform_output.accesskit_update.map_or_else(Vec::new, |update| update.nodes);
    }
    // The frames set the language from the preference; the names are looked up in it before English is put back.
    let names: Vec<(String, String)> = names.iter().map(|name| ((*name).to_owned(), crate::i18n::t(name).to_owned())).collect();
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let rect = |node: &Node| node.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)));
    let by_id: HashMap<NodeId, &Node> = nodes.iter().map(|(id, n)| (*id, n)).collect();
    let under = |root: NodeId| {
        let mut found = Vec::new();
        let mut todo = vec![root];
        while let Some(id) = todo.pop() {
            let Some(node) = by_id.get(&id) else { continue };
            if let (Some(label), Some(r)) = (node.label(), rect(node)) {
                found.push((label.to_owned(), r, node.role()));
            }
            todo.extend(node.children().iter().copied());
        }
        found
    };
    let mut bodies = nodes.iter().filter(|(_, n)| n.role() == Role::TabPanel).filter_map(|(id, n)| Some((rect(n)?, under(*id))));
    let found = match place {
        Place::Docked => {
            assert!(!names.is_empty(), "a docked panel is found by the names it shows");
            bodies.find(|(_, named)| names.iter().all(|(_, shown)| named.iter().any(|(label, _, _)| label == shown)))
        }
        Place::Floating(_) => bodies.find(|(r, _)| (r.left() - AT).abs() < 1.0),
    };
    let (body, named) = found.unwrap_or_else(|| panic!("no {panel} panel at {place:?} in {lang}"));
    if let Place::Floating(width) = place {
        assert!(body.width() <= width + 1.0, "{panel}'s body {body:?} is wider than the {width} the float asked for");
    }
    let keeps_width = |role: &Role| matches!(role, Role::Button | Role::CheckBox | Role::RadioButton | Role::Switch | Role::Image);
    let own_width = named.iter().filter(|(_, _, role)| keeps_width(role)).map(|(label, r, _)| (label.clone(), *r)).collect();
    let nodes = named.into_iter().map(|(label, r, _)| (label, r)).collect();
    Shown { body, nodes, own_width, names }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use craft::ui::buttons::Button;
    use craft::ui::contract::Show as _;
    use egui::{Pos2, Rect, Ui, vec2};
    use vectorcraft_engine::Session;

    use super::{Panel, ROOM, Shown};
    use crate::VectorcraftApp;

    /// A button at the top of the room and one a room's height below it, past the bottom of the window.
    fn show(_: &mut VectorcraftApp, ui: &mut Ui) {
        Button::new("Above").show(ui);
        ui.allocate_space(vec2(100.0, ROOM.y));
        Button::new("Below").show(ui);
    }

    /// The message of the panic `drive` ends with, or `None` when it returns.
    fn panic_of(drive: impl FnOnce()) -> Option<String> {
        let payload = catch_unwind(AssertUnwindSafe(drive)).err()?;
        payload.downcast_ref::<String>().cloned().or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
    }

    #[test]
    fn a_control_below_the_window_is_out_of_view_and_cannot_be_clicked_or_pressed() {
        let mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), show);
        // The fixture's window is as tall as the room and at least 800 points wide.
        let window = Rect::from_min_size(Pos2::ZERO, ROOM.max(vec2(800.0, 600.0)));
        let below = panel.rect("Below");
        assert!(below.top() > window.bottom(), "the button is drawn below the window {window:?}: {below:?}");
        assert!(panel.in_view("Above"), "the button at the top is in view");
        assert!(!panel.in_view("Below"), "the button below the window is out of view: {below:?}");
        assert_eq!(panic_of(|| panel.click("Above")), None, "the button at the top takes a click");
        for (driver, message) in [("click", panic_of(|| panel.click("Below"))), ("press", panic_of(|| panel.press("Below")))] {
            let message = message.unwrap_or_else(|| panic!("{driver} on the button below the window went ahead"));
            let expected = format!("\"Below\" at {below:?} has its center outside the window {window:?}");
            assert!(message.starts_with(&expected), "{driver} fails naming the control, its rect and the window: {message}");
        }
    }

    /// A panel `right` points wide whose rows end at `row_end`: a field on a line of its own that spans the row, and
    /// below it the 26 pt buttons `buttons`, 32 pt apart from x 100, that a row of that width squeezes as it runs out
    /// of room.
    fn rows(right: f32, row_end: f32, buttons: &[&str]) -> Shown {
        let at = |x: f32| Rect::from_min_max(Pos2::new(x.min(row_end), 40.0), Pos2::new((x + 26.0).min(row_end), 66.0));
        let buttons: Vec<(String, Rect)> = buttons.iter().zip(0u8..).map(|(name, i)| ((*name).to_owned(), at(100.0 + f32::from(i) * 32.0))).collect();
        let mut nodes = vec![("Field".to_owned(), Rect::from_min_max(Pos2::new(10.0, 0.0), Pos2::new(row_end, 26.0)))];
        nodes.extend(buttons.iter().cloned());
        Shown { body: Rect::from_min_max(Pos2::ZERO, Pos2::new(right, 900.0)), nodes, own_width: buttons, names: Vec::new() }
    }

    /// The control names of `lines` ([`Shown::past_named`] or [`Shown::cut_off`] lines), sorted.
    fn named(lines: &[String]) -> Vec<String> {
        let mut names: Vec<String> = lines.iter().filter_map(|line| line.split(" at ").next()?.split(" shown ").next()).map(str::to_owned).collect();
        names.sort();
        names
    }

    #[test]
    fn a_narrow_panel_cuts_off_the_buttons_a_full_row_squeezes_but_not_a_narrowed_field() {
        let names = ["Field", "First", "Second", "Third"];
        let (wide, narrow) = (rows(600.0, 590.0, &names[1..]), rows(150.0, 140.0, &names[1..]));
        // Second is squeezed to 8 pt and Third to no width, both inside the body; the field narrows to fit. Third,
        // both past the row and narrower, is listed once.
        let cut = narrow.cut_off(&wide, &names);
        assert_eq!(named(&cut), ["Second", "Third"], "{cut:?}");
        let past = narrow.past_named(&names);
        assert_eq!(named(&past), ["Third"], "past_named lists the control with no width: {past:?}");
        assert!(wide.cut_off(&wide, &names).is_empty(), "a panel with room cuts nothing off");
    }

    #[test]
    fn controls_that_share_a_name_are_compared_narrowest_first_and_by_count() {
        // Two Same buttons, the second squeezed to 8 pt: listed once, whichever comes first.
        let (wide, narrow) = (rows(600.0, 590.0, &["Same", "Same"]), rows(150.0, 140.0, &["Same", "Same"]));
        let mut swapped = rows(150.0, 140.0, &["Same", "Same"]);
        swapped.own_width.reverse();
        for shown in [&narrow, &swapped] {
            let cut = shown.cut_off(&wide, &["Same"]);
            assert_eq!(cut.len(), 1, "{cut:?}");
            assert!(cut[0].starts_with("Same at") && cut[0].contains("26 pt wide"), "{cut:?}");
        }
        // Same buttons 26 and 40 pt wide, listed in the other order, are not cut off.
        let uneven = || {
            let mut shown = rows(600.0, 590.0, &["Same", "Same"]);
            shown.own_width[1].1.max.x = shown.own_width[1].1.min.x + 40.0;
            shown
        };
        let mut reordered = uneven();
        reordered.own_width.reverse();
        assert!(reordered.cut_off(&uneven(), &["Same"]).is_empty(), "the same widths in another order are not cut off");
        // A panel that shows one Same where the wide one shows two lists the name.
        let one = rows(600.0, 590.0, &["Same"]);
        let counted = one.cut_off(&wide, &["Same"]);
        assert_eq!(counted, ["Same shown 1 times, 2 with room to spare"]);
        assert_eq!(named(&counted), ["Same"]);
    }
}
