use vectorcraft_ui_egui::{
    VectorcraftApp,
    dialogs::{new_document_without_dialog as create_without_dialog, open_new_document as open},
};

mod tests {
    use crate::tests::panel_harness::Panel;
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;

    include!("../../../ui-egui/src/tests/support/dialogs/new_document/tests.rs");

    /// Orientation shows a page icon for Portrait and for Landscape, named for screen readers, as production's buttons
    /// did; before, it showed the words, and Landscape, cut short, ran into Artboards.
    #[test]
    fn orientation_shows_two_page_icons_beside_artboards() {
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let drawn: Vec<(String, egui::Pos2)> = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), (transform * t.visual_bounding_rect()).center()))
            .collect();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let bounds = |label: &str, role: egui::accesskit::Role| {
            let (_, n) = nodes.iter().find(|(_, n)| n.label() == Some(label) && n.role() == role).unwrap_or_else(|| panic!("no {role:?} {label}"));
            n.bounds().expect("bounds")
        };
        let landscape = bounds("Landscape", egui::accesskit::Role::RadioButton);
        let artboards = bounds("Artboards", egui::accesskit::Role::SpinButton);
        // Artboards follows Landscape on its line, or wraps below it when the column has no room for it.
        assert!(landscape.x1 <= artboards.x0 || landscape.y1 <= artboards.y0, "Landscape {landscape:?} stays clear of Artboards {artboards:?}");
        let group = bounds("Orientation", egui::accesskit::Role::RadioGroup);
        let inside: Vec<_> = drawn
            .iter()
            .filter(|(_, at)| (group.x0..=group.x1).contains(&f64::from(at.x)) && (group.y0..=group.y1).contains(&f64::from(at.y)))
            .collect();
        assert!(inside.is_empty(), "the segments draw icons, not words: {inside:?}");
    }

    /// Each preset card rests on a tile, a light veil of the scrim over the dialog's surface, with its paper on it, so a
    /// card that is not selected still stands apart from the dialog.
    #[test]
    fn resting_preset_cards_stand_on_a_tile() {
        use craft::ui::runtime::env::Env;
        use craft::ui::style::rgba_color;
        let mut scrim = egui::Color32::TRANSPARENT;
        let mut theme =
            crate::testing::ui_context().run_ui(Default::default(), |ui| scrim = rgba_color(Env::of(ui).tokens.tokens().color.surface.scrim));
        // The test reads the theme; no renderer applies the frame's textures.
        theme.textures_delta.clear();
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let nodes = out.platform_output.accesskit_update.as_ref().map(|u| u.nodes.clone()).unwrap_or_default();
        // The Home screen's own document cards stand behind the dialog, and the update lists nodes in no fixed order:
        // the card is looked for under the dialog only.
        let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|(id, n)| (*id, n)).collect();
        let mut in_dialog = Vec::new();
        let mut stack: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Dialog).map(|(id, _)| *id).collect();
        while let Some(id) = stack.pop() {
            if let Some(node) = by_id.get(&id) {
                in_dialog.push(*node);
                stack.extend(node.children().iter().copied());
            }
        }
        let cards: Vec<_> = in_dialog
            .iter()
            .filter(|n| n.role() == egui::accesskit::Role::ListItem && n.label().is_some_and(|l| !l.is_empty()) && n.is_selected() == Some(false))
            .filter_map(|n| n.bounds())
            .map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
            .collect();
        // The cards' pane scrolls, and a card it cuts off reports only its shown part, shorter than the others: the
        // cards it shows whole are checked.
        let whole = cards.iter().map(|card| card.height()).fold(0.0, f32::max);
        let cards: Vec<_> = cards.into_iter().filter(|card| card.height() >= whole - 1.0).collect();
        assert!(!cards.is_empty(), "a preset card that is not selected");
        let shapes = crate::tests_labels::flat_painted_shapes(&out.shapes);
        let rects: Vec<_> = shapes.iter().filter_map(|shape| if let egui::Shape::Rect(rect) = shape { Some(rect) } else { None }).collect();
        let veil = |fill: egui::Color32| fill.a() > 0 && fill.a() < scrim.a() && fill.to_opaque() == scrim.to_opaque();
        for card in cards {
            assert!(
                rects.iter().any(|rect| veil(rect.fill) && rect.rect.contains_rect(card.shrink(1.0)) && card.expand(1.0).contains_rect(rect.rect)),
                "a veil of the scrim {scrim:?} covers the resting card {card:?}: {:?}",
                rects.iter().filter(|rect| card.expand(1.0).contains_rect(rect.rect)).map(|rect| (rect.rect, rect.fill)).collect::<Vec<_>>()
            );
            assert!(rects.iter().any(|rect| rect.fill == egui::Color32::WHITE && card.contains_rect(rect.rect)), "the card's paper is on the tile");
        }
    }

    /// New Without Dialog makes the document the dialog opens on: the copied art's size with the preference on, and
    /// the most recent entry with it off.
    #[test]
    fn new_without_dialog_uses_the_copied_art_size_when_enabled() {
        let mut app = copied_rectangle(300.0, 500.0, true);
        let bounds = app.session.clipboard.bounds().unwrap();
        create_without_dialog(&mut app).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_eq!((board.width(), board.height()), (bounds.width(), bounds.height()));

        let mut app = copied_rectangle(300.0, 500.0, false);
        let bounds = app.session.clipboard.bounds().unwrap();
        create_without_dialog(&mut app).unwrap();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert_ne!((board.width(), board.height()), (bounds.width(), bounds.height()));
    }

    /// Recent is headed as the recent documents it lists, and Saved is the second tab, right after Recent; before,
    /// Recent read "Blank Document Presets (n)" and Saved was the last tab.
    #[test]
    fn recent_heads_its_documents_and_saved_follows_it() {
        use egui::accesskit::Role;
        let mut app = app();
        app.run("file.new", json!({"preset": "Letter"})).unwrap();
        app.run("file.new", json!({"preset": "Web 1920×1080"})).unwrap();
        open(&mut app);
        let out = laid_out(&mut app);
        let drawn: Vec<String> = crate::tests_labels::text_shapes(&out).into_iter().map(|(t, _)| t.galley.text().to_uppercase()).collect();
        assert!(drawn.iter().any(|t| t == "YOUR RECENT ITEMS (2)"), "Recent counts its two documents: {drawn:?}");
        assert!(!drawn.iter().any(|t| t.starts_with("BLANK DOCUMENT PRESETS")), "Recent is not headed as presets: {drawn:?}");
        // The Home screen behind the dialog has tabs of its own: only the dialog's are read.
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let by_id: std::collections::HashMap<_, _> = nodes.iter().map(|(id, n)| (*id, n)).collect();
        let mut stack: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == Role::Dialog).map(|(id, _)| *id).collect();
        let mut tabs = Vec::new();
        while let Some(id) = stack.pop() {
            if let Some(node) = by_id.get(&id) {
                if let (Role::Tab, Some(label), Some(b)) = (node.role(), node.label(), node.bounds()) {
                    tabs.push((b.x0, label.to_owned()));
                }
                stack.extend(node.children().iter().copied());
            }
        }
        tabs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let order: Vec<&str> = tabs.iter().map(|(_, label)| label.as_str()).collect();
        assert!(order.len() > 2, "the dialog's tabs: {order:?}");
        assert_eq!(order[..2], ["Recent", "Saved"], "Saved follows Recent: {order:?}");
    }

    /// The four Bleed fields stay inside the narrow dialog, with a stack gap before the second row's captions.
    #[test]
    fn bleed_fields_stay_inside_the_dialog() {
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |update| update.nodes.as_slice());
        let bounds = |label: Option<&str>, role: egui::accesskit::Role| {
            let found = nodes.iter().find(|(_, n)| n.role() == role && label.is_none_or(|l| n.label() == Some(l)));
            let (_, n) = found.unwrap_or_else(|| panic!("no {role:?} {label:?}"));
            n.bounds().expect("bounds")
        };
        let dialog = bounds(None, egui::accesskit::Role::Dialog);
        let [top, bottom, left, right] = ["Top", "Bottom", "Left", "Right"].map(|side| bounds(Some(side), egui::accesskit::Role::SpinButton));
        for field in [top, bottom, left, right] {
            assert!(dialog.x0 <= field.x0 && field.x1 <= dialog.x1, "Bleed field {field:?} stays inside the dialog {dialog:?}");
        }
        let first_row_end = top.y1.max(bottom.y1);
        let stack = f64::from(craft::theme::sizes::builtin(craft::theme::Size::Comfortable).base.space.gap.stack);
        for (side, field) in [("Left", left), ("Right", right)] {
            let caption = crate::tests_labels::text_shapes(&out)
                .into_iter()
                .filter(|(text, _)| text.galley.text() == side)
                .map(|(text, transform)| f64::from((transform * text.galley.rect.translate(text.pos.to_vec2())).top()))
                .find(|y| *y >= first_row_end && *y < field.y0)
                .unwrap_or_else(|| panic!("no {side} caption above {field:?} in the second Bleed row"));
            let gap = caption - first_row_end;
            assert!(gap + 0.5 >= stack, "{side} caption stands {gap} points below the first Bleed row");
        }
    }

    /// The title and tabs stand apart, and Preset Details uses the comfortable stack gap even in the compact layout.
    /// Height sits that far below Width, and Bleed that far below Height.
    #[test]
    fn preset_details_rows_stand_a_stack_gap_apart() {
        let stack = craft::theme::sizes::builtin(craft::theme::Size::Comfortable).base.space.gap.stack;
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let captions: Vec<(String, egui::Rect)> = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), transform * t.visual_bounding_rect()))
            .collect();
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let field = |label: &str| {
            let (_, n) = nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label) && n.role() == egui::accesskit::Role::SpinButton)
                .unwrap_or_else(|| panic!("no field {label}"));
            n.bounds().expect("bounds")
        };
        let (width, height, top) = (field("Width"), field("Height"), field("Top"));
        let caption_below = |text: &str, y: f64| {
            captions.iter().filter(|(t, r)| t == text && f64::from(r.top()) >= y - 1.0).map(|(_, r)| f64::from(r.top())).fold(f64::INFINITY, f64::min)
        };
        let (_, title) = captions.iter().find(|(name, _)| name == "New Document").expect("the dialog title");
        let title_bottom = f64::from(title.bottom());
        let recent = caption_below("Recent", title_bottom);
        let gap = recent - title_bottom;
        assert!(recent.is_finite() && gap + 0.5 >= f64::from(stack), "Recent sits {gap} points below the title, at least the stack gap {stack}");
        let height_caption = caption_below("Height", width.y1);
        assert!(height_caption.is_finite(), "no Height caption stands below the Width field {width:?}");
        let gap = height_caption - width.y1;
        assert!(gap + 0.5 >= f64::from(stack), "the Height caption stands {gap} below Width, at least the stack gap {stack}");
        let bleed_caption = caption_below("Bleed", height.y1);
        assert!(bleed_caption < top.y0, "Bleed's caption {bleed_caption} stands above its Top field {top:?}");
        let gap = bleed_caption - height.y1;
        assert!(gap + 0.5 >= f64::from(stack), "the Bleed caption stands {gap} below Height, at least the stack gap {stack}");
    }

    /// More Settings and Manage Profiles stand side by side, each as wide as its words, not across the whole column.
    #[test]
    fn more_settings_and_manage_profiles_stand_in_a_row() {
        let mut app = app();
        open(&mut app);
        let out = laid_out(&mut app);
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        let bounds = |label: &str, role: egui::accesskit::Role| {
            let (_, n) = nodes.iter().find(|(_, n)| n.label() == Some(label) && n.role() == role).unwrap_or_else(|| panic!("no {role:?} {label}"));
            n.bounds().expect("bounds")
        };
        let more = bounds("More Settings", egui::accesskit::Role::Button);
        let manage = bounds("Manage Profiles", egui::accesskit::Role::Button);
        assert!(more.x1 <= manage.x0 && (more.y0 - manage.y0).abs() < 1.0, "Manage Profiles {manage:?} follows More Settings {more:?} on its line");
    }

    /// A Social card's name leaves its size to the card's size line, so a long translation is not cut. Presets that
    /// only their sizes tell apart keep them in their names.
    #[test]
    fn social_cards_draw_their_names_whole_in_german() {
        use crate::i18n::LangExt as _;
        let lang = crate::i18n::Lang::from_code("de").unwrap();
        let mut app = app();
        app.session.prefs.interface_language = "de".into();
        crate::i18n::set_current(lang);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1440.0, 900.0));
        open(&mut panel.app());
        panel.frame();
        panel.frame();
        panel.click(crate::i18n::tr(lang, "Social"));
        panel.frame();
        let cut = panel.cut_texts();
        let shown = panel.texts();
        let post = crate::i18n::tr(lang, "Social Square Post 1080×1080").strip_suffix(" 1080×1080").unwrap();
        assert_eq!(panel.painted(post).len(), 1, "the name without its size: {shown:?}");
        assert!(!cut.iter().any(|t| t == post), "the name is whole: {cut:?}");
        let size = |t: &str| t.starts_with("1080 × 1080 ");
        assert_eq!(shown.iter().filter(|(t, _)| size(t)).count(), 1, "the size is on its own line: {shown:?}");
        assert!(!cut.iter().any(|t| size(t)), "the size is whole: {cut:?}");
        panel.click(crate::i18n::tr(lang, "Mobile"));
        panel.frame();
        let phone = crate::i18n::tr(lang, "Phone 390×844");
        assert!(phone.ends_with("390×844"));
        assert_eq!(panel.painted(phone).len(), 1, "one phone of several keeps its size: {:?}", panel.texts());
    }

    /// The accessibility nodes of New Document opened in a window of `width` by `height`: role, name and bounds.
    fn dialog_nodes(width: f32, height: f32) -> Vec<(egui::accesskit::Role, String, egui::accesskit::Rect)> {
        let mut app = app();
        open(&mut app);
        let out = laid_out_in(&mut app, egui::vec2(width, height));
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        nodes.iter().filter_map(|(_, n)| Some((n.role(), n.label()?.to_owned(), n.bounds()?))).collect()
    }

    /// The bounds of the node named `name` in `role`.
    fn node(nodes: &[(egui::accesskit::Role, String, egui::accesskit::Rect)], name: &str, role: egui::accesskit::Role) -> egui::accesskit::Rect {
        nodes.iter().find(|(r, n, _)| *r == role && n == name).map(|(_, _, b)| *b).unwrap_or_else(|| panic!("no {role:?} {name}"))
    }

    /// The name field is named Document Name; before, screen readers read it as plain Name.
    #[test]
    fn new_document_names_its_name_field_document_name() {
        use egui::accesskit::Role;
        let nodes = dialog_nodes(1280.0, 900.0);
        let field = |name: &str| nodes.iter().any(|(role, label, _)| *role == Role::TextInput && label == name);
        assert!(field("Document Name"), "a text field named Document Name");
        assert!(!field("Name"), "no text field named plain Name");
    }

    /// Every Preset Details label stands above its field, at the field's left edge; before, Width, Height,
    /// Orientation, Artboards, the Bleed sides and Background Contents sat right-aligned beside their fields.
    #[test]
    fn new_document_labels_sit_above_their_fields() {
        use egui::accesskit::Role;
        let nodes = dialog_nodes(1280.0, 900.0);
        for (name, role) in [
            ("Width", Role::SpinButton),
            ("Height", Role::SpinButton),
            ("Orientation", Role::RadioGroup),
            ("Artboards", Role::SpinButton),
            ("Top", Role::SpinButton),
            ("Bottom", Role::SpinButton),
            ("Left", Role::SpinButton),
            ("Right", Role::SpinButton),
            ("Background Contents", Role::ComboBox),
        ] {
            let (label, field) = (node(&nodes, name, Role::Label), node(&nodes, name, role));
            assert!(label.y1 <= field.y0 + 0.5, "the {name} label {label:?} stands above its field {field:?}");
            assert!((label.x0 - field.x0).abs() <= 1.0, "the {name} label {label:?} starts at its field's left edge {field:?}");
        }
        // The details column the dialog opens with is narrow: Top and Bottom share a row above Left and Right, and the
        // link button follows Right.
        let sides = ["Top", "Bottom", "Left", "Right"].map(|side| node(&nodes, side, Role::SpinButton));
        for pair in [[sides[0], sides[1]], [sides[2], sides[3]]] {
            assert!(pair[0].y0 == pair[1].y0 && pair[0].x1 <= pair[1].x0, "two sides to a row, in order: {sides:?}");
        }
        assert!(sides[1].y1 <= sides[2].y0, "Left and Right stand under Top and Bottom: {sides:?}");
        let link = node(&nodes, "Make all settings the same", Role::Button);
        assert!(sides[3].x1 <= link.x0 && link.y0 < sides[3].y1 && sides[3].y0 < link.y1, "the link button {link:?} follows Right {sides:?}");
    }

    /// At the size the dialog opens at the preset cards stand three to a row, with the details column beside them.
    #[test]
    fn new_document_presets_show_three_columns_at_the_default_size() {
        use egui::accesskit::Role;
        let nodes = dialog_nodes(1280.0, 900.0);
        let list = node(&nodes, "Blank Document Presets", Role::ListBox);
        let inside = |b: &egui::accesskit::Rect| list.x0 <= b.x0 && b.x1 <= list.x1 && list.y0 <= b.y0 && b.y1 <= list.y1;
        let cards: Vec<_> = nodes.iter().filter(|(r, _, b)| *r == Role::ListItem && inside(b)).map(|(_, _, b)| *b).collect();
        let first = cards.iter().map(|b| b.y0).fold(f64::INFINITY, f64::min);
        let row = cards.iter().filter(|b| (b.y0 - first).abs() < 0.5).count();
        assert_eq!(row, 3, "three cards to the first row: {cards:?}");
        let details = node(&nodes, "Width", Role::SpinButton);
        assert!(cards.iter().all(|b| b.x1 < details.x0), "the cards stay left of the details column");
    }

    /// In a 900 by 700 window every Preset Details control ends inside the dialog; before, the Bleed row's Left and
    /// Right fields ran past its right edge.
    #[test]
    fn new_document_details_are_not_clipped_at_the_right_edge() {
        use egui::accesskit::Role;
        for (width, height) in [(900.0, 700.0), (1280.0, 900.0)] {
            let nodes = dialog_nodes(width, height);
            let dialog = nodes.iter().find(|(r, _, _)| *r == Role::Dialog).map(|(_, _, b)| *b).expect("the dialog");
            for (name, role) in [
                ("Width", Role::SpinButton),
                ("Units", Role::ComboBox),
                ("Height", Role::SpinButton),
                ("Landscape", Role::RadioButton),
                ("Artboards", Role::SpinButton),
                ("Top", Role::SpinButton),
                ("Bottom", Role::SpinButton),
                ("Left", Role::SpinButton),
                ("Right", Role::SpinButton),
                ("Make all settings the same", Role::Button),
                ("Background Contents", Role::ComboBox),
                ("More Settings", Role::Button),
                ("Manage Profiles", Role::Button),
            ] {
                let field = node(&nodes, name, role);
                assert!(field.x1 <= dialog.x1 - 8.0, "{width}x{height}: {name} {field:?} ends inside the dialog {dialog:?}");
            }
            let (portrait, landscape) = (node(&nodes, "Portrait", Role::RadioButton), node(&nodes, "Landscape", Role::RadioButton));
            assert!(portrait.y0 == landscape.y0 && portrait.x1 <= landscape.x0, "{width}x{height}: Portrait and Landscape side by side");
        }
    }

    /// In small windows Height and Artboards share a row, Orientation's two buttons stand side by side, and the Bleed
    /// fields stand in one row, or in two rows of two when the column is narrow, with the link button after Right;
    /// before, at 800 by 600 Orientation's buttons stood one above the other between Height and Artboards.
    #[test]
    fn new_document_details_stay_in_rows_in_small_windows() {
        use egui::accesskit::Role;
        for (width, height) in [(800.0, 600.0), (640.0, 500.0), (900.0, 700.0)] {
            let nodes = dialog_nodes(width, height);
            let at = format!("{width}x{height}");
            let dialog = nodes.iter().find(|(r, _, _)| *r == Role::Dialog).map(|(_, _, b)| *b).expect("the dialog");
            let (portrait, landscape) = (node(&nodes, "Portrait", Role::RadioButton), node(&nodes, "Landscape", Role::RadioButton));
            assert!(portrait.y0 == landscape.y0 && portrait.x1 <= landscape.x0, "{at}: Portrait {portrait:?} beside Landscape {landscape:?}");
            let (h, a) = (node(&nodes, "Height", Role::SpinButton), node(&nodes, "Artboards", Role::SpinButton));
            assert!(h.y0 == a.y0 && h.x1 <= a.x0, "{at}: Height {h:?} and Artboards {a:?} share a row");
            assert!(a.y1 <= portrait.y0 || landscape.x1 <= a.x0, "{at}: Orientation {landscape:?} stays clear of Artboards {a:?}");
            let [top, bottom, left, right] = ["Top", "Bottom", "Left", "Right"].map(|side| node(&nodes, side, Role::SpinButton));
            // A column wide enough holds the four fields in one row; a narrower one, in two rows of two.
            let one_row = [bottom, left, right].iter().all(|f| f.y0 == top.y0) && top.x1 <= bottom.x0 && bottom.x1 <= left.x0 && left.x1 <= right.x0;
            let two_rows = top.y0 == bottom.y0 && left.y0 == right.y0 && top.y1 <= left.y0 && top.x0 == left.x0 && bottom.x0 == right.x0;
            let two_rows = two_rows && top.x1 <= bottom.x0 && left.x1 <= right.x0;
            assert!(one_row || two_rows, "{at}: the Bleed fields stand in one row or two: {top:?} {bottom:?} {left:?} {right:?}");
            let link = node(&nodes, "Make all settings the same", Role::Button);
            assert!(right.x1 <= link.x0 && link.x1 <= dialog.x1, "{at}: the link button {link:?} follows Right {right:?} inside {dialog:?}");
        }
    }
}
