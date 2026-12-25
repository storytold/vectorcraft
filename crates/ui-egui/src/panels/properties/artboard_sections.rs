//! The Properties panel's Edit Artboards sections (the Artboard tool) and the artboard size controls
//! the Control bar and Artboard Options share.

use craft::behavior::{IconId, Mixed};
use craft::color_ui::ui::{Paint, PaintChip};
use craft::keymap::CommandRef;
use craft::theme::Srgba;
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Sizing, Trigger};
use craft::ui::controls::disclosure::DisclosureGlyph;
use craft::ui::form::Field;
use craft::ui::layout_components::{Grid, Row};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::Select;
use craft::ui::primitives::IconSpec;
use craft::ui::text::TextField;
use egui::Ui;
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_engine::cmd::newdoc;

use super::object_sections::HALVES;
use crate::VectorcraftApp;
use crate::dialogs::artboard_options;
use crate::page_glyphs::PageGlyph;
use crate::panels::{artboards, transform};

/// Edit Artboards (the Artboard tool): a Transform section with the active artboard's reference
/// point, position and size (a new W or H, preset or orientation goes to the selected artboards
/// in one undo step, skipping locked artboards among the other selected ones), its preset and
/// orientation, and Move and Scale Artwork with Artboard with Include Locked and Hidden between
/// them; then an Artboards section with its name (edited to rename it), the Artboard Options icon, its Fill, Guide Label, display
/// marks and Video Ruler Pixel Aspect Ratio (also for every selected artboard), New Artboard and Delete Artboard;
/// Global with Artboard Options' three application preferences; and Quick Actions: Rearrange All and Exit back to the
/// Selection tool.
pub(super) fn artboard_sections(app: &mut VectorcraftApp, ui: &mut Ui) {
    let n = app.session.active().map_or(0, |d| d.doc.artboards.len());
    let i = artboards::selected(app, n);
    let ab = app.session.active().and_then(|d| d.doc.artboards.get(i)).cloned();
    if let Some(ab) = &ab {
        super::section(tl!("Transform")).show(ui, |ui, _| {
            transform::artboard_fields(app, ui, i, ab.rect);
            artboard_size_row(app, ui, i, ab.rect.width(), ab.rect.height());
            artboards::art_options(app, ui);
        });
    }
    super::section(tl!("Artboards")).show(ui, |ui, _| {
        if let Some(ab) = &ab {
            Field::new(tl!("Name:")).show(ui, |ui, _| {
                Row::new().show(ui, |ui, _| {
                    // The field shows the name as it is (names are never translated). A blank name is refused:
                    // the field shows the old one again.
                    let out = TextField::new(tl!("Name"), Bind::given(ab.name.clone())).edit_target(artboards::name_target(app, i, ab.id)).show(ui);
                    if let Some(text) = out.events.committed() {
                        let name = text.trim();
                        if !name.is_empty() && name != ab.name {
                            app.run("artboard.setProps", json!({ "index": i, "name": name })).ok();
                        }
                    }
                    IconButton::command(IconId::new("dc-artboard-options"), CommandRef::with_params("tool.options", json!({ "tool": "artboard" })))
                        .label(tl!("Artboard Options"))
                        .show(ui);
                });
            });
            artboard_fill_row(app, ui, i, ab.color);
            crate::dialogs::artboard_guide_label::row(app, ui, i, ab.guide_label);
            artboard_options::properties_marks(app, ui, i);
        }
        Grid::new(&HALVES).show(ui, |ui, _| {
            if Button::new(tl!("New Artboard")).sizing(Sizing::FillWidth).show(ui).clicked() {
                artboards::add_new(app);
            }
            let deletable = n > 1 && !artboards::deletable(app, n).is_empty();
            if Button::new(tl!("Delete Artboard")).enabled(deletable).sizing(Sizing::FillWidth).show(ui).clicked() {
                artboards::delete_selected(app);
            }
        });
    });
    super::section(tl!("Global")).show(ui, |ui, _| artboard_options::properties_globals(app, ui));
    super::section(tl!("Quick Actions")).show(ui, |ui, _| quick_actions_buttons(ui, n));
}

/// The Artboard tool's actions, shared with the standalone panel.
pub(super) fn quick_actions_buttons(ui: &mut Ui, n: usize) {
    Grid::new(&HALVES).show(ui, |ui, _| {
        rearrange_button(ui, n);
        Button::command(CommandRef::with_params("tool.select", json!({ "tool": "selection" }))).label(tl!("Exit")).sizing(Sizing::FillWidth).show(ui);
    });
}

/// Rearrange All: opens Rearrange All Artboards; disabled with fewer than two artboards.
pub(super) fn rearrange_button(ui: &mut Ui, artboards: usize) {
    Button::command(CommandRef::with_params("ui.menuDialog", json!({ "command": "artboard.rearrange" })))
        .label(tl!("Rearrange All"))
        .enabled(artboards > 1)
        .sizing(Sizing::FillWidth)
        .show(ui);
}

/// A preset `pw` × `ph` turned to an artboard's orientation (`landscape`, or portrait; a square
/// preset as it is).
fn turned(landscape: bool, pw: f64, ph: f64) -> (f64, f64) {
    if (pw > ph) == landscape || pw == ph { (pw, ph) } else { (ph, pw) }
}

/// The commands of the Preset menu's Fit to Artwork Bounds and Fit to Selected Art.
const FITS: [&str; 2] = ["artboard.fitToArt", "artboard.fitToSelection"];

/// Artboard `i`'s size preset (New Document's saved and built-in presets, by category, either way
/// round; Custom when its `w` × `h` points match none) and its orientation, here and in the Control
/// bar. A preset sizes each selected artboard in its own orientation; an orientation swaps the
/// width and height of each selected artboard that is not square and not already in it. Each
/// top-left corner stays put. The menu's Fit to Artwork Bounds and Fit to Selected Art run the Object › Artboards
/// commands: the first fits each selected artboard that is not locked and has art to that art, the second the active
/// artboard to the selection.
pub(crate) fn artboard_size_row(app: &mut VectorcraftApp, ui: &mut Ui, i: usize, w: f64, h: f64) {
    let fits = FITS.map(|id| crate::menus::control_enabled(app, id));
    let (choice, fit) = artboard_size_controls(ui, &artboard_presets(app), w, h, fits);
    if let Some(selection) = fit
        && let Err(e) = app.run(FITS[usize::from(selection)], json!({}))
    {
        app.status(e);
    }
    let Some(choice) = choice else { return };
    let scale_art = artboards::scale_art(app);
    let indices = artboards::resized_with(app, i);
    if let Err(e) = artboards::set_props(app, &indices, json!({ "scaleArt": scale_art }), |j, r| {
        let (width, height) = choice.size_for(r.width(), r.height())?;
        Some(json!({ "index": j, "width": width, "height": height }))
    }) {
        app.status(e);
    }
}

/// A shared picker choice, applied separately to each artboard's orientation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ArtboardSizeChoice {
    Preset(f64, f64),
    Orientation(bool),
}

impl ArtboardSizeChoice {
    pub(crate) fn size_for(self, w: f64, h: f64) -> Option<(f64, f64)> {
        match self {
            Self::Preset(pw, ph) => Some(turned(w > h, pw, ph)),
            Self::Orientation(landscape) if (w > h) != landscape && w != h => Some((h, w)),
            Self::Orientation(_) => None,
        }
    }
}

/// The presets the size menu lists, by category: New Document's lists without Recent (it holds
/// documents made, not presets) and without empty ones.
pub(crate) fn artboard_presets(app: &VectorcraftApp) -> Vec<(&'static str, Vec<newdoc::DocSettings>)> {
    newdoc::category_names()
        .filter(|c| !c.eq_ignore_ascii_case("Recent"))
        .filter_map(|c| Some((c, newdoc::category(&app.session, c)?)))
        .filter(|(_, l)| !l.is_empty())
        .collect()
}

/// A portrait page, the Portrait button's icon.
static PORTRAIT: PageGlyph = PageGlyph { landscape: false };
/// A landscape page, the Landscape button's icon.
static LANDSCAPE: PageGlyph = PageGlyph { landscape: true };

/// The Preset menu and the Portrait and Landscape buttons. Dialogs keep the chosen size in their
/// draft until OK. The menu starts with Fit to Artwork Bounds and Fit to Selected Art, each enabled by
/// its entry of `fits`; the second return value is a chosen Fit: false for Fit to Artwork Bounds, true
/// for Fit to Selected Art.
pub(crate) fn artboard_size_controls(
    ui: &mut Ui,
    presets: &[(&'static str, Vec<newdoc::DocSettings>)],
    w: f64,
    h: f64,
    fits: [bool; 2],
) -> (Option<ArtboardSizeChoice>, Option<bool>) {
    let landscape = w > h;
    let same = |s: &newdoc::DocSettings| {
        let (pw, ph) = turned(landscape, s.width, s.height);
        (pw - w).abs() < 0.01 && (ph - h).abs() < 0.01
    };
    let current = presets.iter().flat_map(|(_, l)| l).find(|s| same(s)).map_or(tl!("Custom"), |s| crate::dialogs::preset_name(&s.name)).to_string();
    // The preset's width and height as listed, or the orientation clicked, or the fit chosen.
    let mut preset = None;
    let mut orientation = None;
    let mut fit = None;
    Field::new(tl!("Preset:")).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let button = Button::new(current.clone()).trailing_icon(DisclosureGlyph::menu_button()).show(ui);
            Menu::new(tl!("Preset")).opened_by(&button.response, Trigger::Click).show(ui, |ui, _| {
                for (selection, label) in [(false, tl!("Fit to Artwork Bounds")), (true, tl!("Fit to Selected Art"))] {
                    if MenuItem::new(label).enabled(fits[usize::from(selection)]).show(ui).ran {
                        fit = Some(selection);
                    }
                }
                craft::ui::display::Divider::horizontal().show(ui);
                for (cat, list) in presets {
                    Menu::submenu_row(ui, tl!(cat).to_string(), |ui, _| {
                        for s in list {
                            if MenuItem::new(crate::dialogs::preset_name(&s.name).to_owned()).radio_mark(same(s)).show(ui).ran {
                                preset = Some((s.width, s.height));
                            }
                        }
                    });
                }
            });
            // Two toggles rather than a segmented control: a click on the shown orientation must still turn
            // the other selected artboards.
            for (is_landscape, label, glyph) in [(false, tl!("Portrait"), &PORTRAIT), (true, tl!("Landscape"), &LANDSCAPE)] {
                let out = ToggleButton::new(label, Bind::given(landscape == is_landscape)).icon(IconSpec::glyph(glyph)).icon_only().show(ui);
                if out.value().is_some() {
                    orientation = Some(is_landscape);
                }
            }
        });
    });
    (preset.map(|(w, h)| ArtboardSizeChoice::Preset(w, h)).or_else(|| orientation.map(ArtboardSizeChoice::Orientation)), fit)
}

/// Artboard `i`'s Fill, its background `color`: the chip shows it (the None paint when the artboard
/// has none, the nearest printable color over a CMYK document) and a click on it opens the Color
/// Picker for the artboard. The list sets None, White or Black (in the document's color mode) or
/// opens the Color Picker.
fn artboard_fill_row(app: &mut VectorcraftApp, ui: &mut Ui, i: usize, color: Option<Color>) {
    let fills = artboards::fill_colors(app);
    let shown = artboards::fill_name(app, color);
    let drawn = color.map(|c| crate::panels::color::indicator_color(app, c));
    let mut entries: Vec<Entry<usize>> = artboards::FILLS.iter().enumerate().map(|(k, name)| Entry::new(k, *name)).collect();
    entries.push(Entry::new(artboards::FILLS.len(), "Color Picker…"));
    let current = artboards::FILLS.iter().position(|name| *name == shown).map_or(Mixed::Mixed, Mixed::Same);
    let mut set = None;
    let mut pick = false;
    Field::new(tl!("Fill:")).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let paint = drawn.map_or(Paint::None, |c| Paint::Solid(Srgba::from_rgb_array(c.to_rgb())));
            // A click only reports: the app's Color Picker opens, not the chip's own popover. The chip is named apart from
            // the list beside it.
            let name = crate::i18n::fmt(tl!("{row} swatch"), &[("row", tl!("Fill"))]);
            let chip = PaintChip::new(name, Bind::given(paint), Srgba::rgb(0.0, 0.0, 0.0)).popover(false).show(ui);
            pick = chip.clicked.is_some();
            let list = Select::new(tl!("Fill"), Bind::given(current), &entries).placeholder(tl!("Custom")).show(ui);
            match list.events.committed().copied() {
                Some(k) if k < fills.len() => set = Some(fills[k]),
                Some(_) => pick = true,
                None => {}
            }
        });
    });
    // A Fill chosen from the list goes to every selected artboard, in one undo step.
    if let Some(c) = set {
        let color = c.as_ref().map(super::super::color_json);
        let indices = artboards::renamed_with(app, i);
        artboards::set_props(app, &indices, json!({}), |j, _| Some(json!({ "index": j, "color": color }))).ok();
    }
    if pick {
        app.run("ui.colorPicker", json!({ "artboard": i })).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        crate::panels::properties::show(app, ui);
        crate::tests::picks::dialogs(app, ui);
    }

    #[test]
    fn artboard_name_keyboard_drafts_cancel_or_commit_once() {
        for commit in [egui::Key::Enter, egui::Key::Tab] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3, "colorMode": "rgb"})).unwrap();
            app.select_tool("artboard");
            artboards::select(&mut app, 0);
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 900.0));
            assert_eq!(artboards::picked(&panel.app(), 3), vec![0]);
            let original = panel.app().session.active().unwrap().doc.clone();
            let revision = panel.app().session.active().unwrap().revision;
            let undo = panel.app().session.active().unwrap().history.undo.len();
            let name = panel.value_role("Name", Role::TEXT_INPUT);

            panel.click_role("Name", Role::TEXT_INPUT);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("Discarded name");
            assert_eq!(panel.value_role("Name", Role::TEXT_INPUT).as_deref(), Some("Discarded name"));
            assert_eq!(panel.app().session.active().unwrap().doc, original, "typing only changes the field's draft");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            assert_eq!(panel.value_role("Name", Role::TEXT_INPUT), name);
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(panel.app().session.active().unwrap().revision, revision);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);

            panel.click_role("Name", Role::TEXT_INPUT);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text("Renamed board");
            panel.key(commit, egui::Modifiers::NONE);
            let renamed = panel.app().session.active().unwrap().doc.clone();
            assert_eq!(renamed.artboards[0].name, "Renamed board");
            assert_eq!(&renamed.artboards[1..], &original.artboards[1..], "other artboards retain their names and properties");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            panel.frame();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }

    /// Proposing a Fill changes neither the backgrounds nor history. A committed choice applies
    /// once to the selected artboards; Color Picker likewise opens only after a committed pick.
    #[test]
    fn artboard_fill_keyboard_proposals_wait_for_a_committed_choice() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3, "colorMode": "rgb"})).unwrap();
        app.select_tool("artboard");
        artboards::select(&mut app, 0);
        app.session.set_tool_option("selected", &json!([0, 2]));
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        assert_eq!(artboards::picked(&panel.app(), 3), vec![0, 2]);
        let original = panel.app().session.active().unwrap().doc.clone();
        let revision = panel.app().session.active().unwrap().revision;
        let undo = panel.app().session.active().unwrap().history.undo.len();
        let fill = panel.value_role("Fill", Role::COMBO_BOX);
        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc, original, "a White proposal does not edit the backgrounds");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.active().unwrap().doc, original);
        assert_eq!(panel.app().session.active().unwrap().revision, revision);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        assert_eq!(panel.value_role("Fill", Role::COMBO_BOX), fill);

        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(
            panel.app().session.active().unwrap().doc.artboards.iter().map(|artboard| artboard.color).collect::<Vec<_>>(),
            vec![Some(Color::WHITE), None, Some(Color::WHITE)]
        );
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().doc, original);

        let color_picker_open =
            |panel: &Panel| panel.app().dialogs().unwrap().with(|host| host.get::<craft::color_ui::ui::ColorPickerDialog>().is_some());
        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        assert!(!color_picker_open(&panel), "a Color Picker proposal does not launch a dialog");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!color_picker_open(&panel));
        panel.click_role("Fill", Role::COMBO_BOX);
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(color_picker_open(&panel));
        panel.click("Cancel");
        assert!(!color_picker_open(&panel));
        assert_eq!(panel.app().session.active().unwrap().doc, original);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }

    const RATIO: &str = "Video Ruler Pixel Aspect Ratio:";

    /// Three artboards with the Artboard tool in use, the first active and `selected` selected.
    fn three_boards(selected: &[usize]) -> VectorcraftApp {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100, "units": "Points", "artboards": 3})).unwrap();
        app.select_tool("artboard");
        artboards::select(&mut app, 0);
        app.session.set_tool_option("selected", &json!(selected));
        app
    }

    fn doc(panel: &Panel) -> vectorcraft_doc::Document {
        vectorcraft_doc::Document::clone(&panel.app().session.active().unwrap().doc)
    }

    fn undo_steps(panel: &Panel) -> usize {
        panel.app().session.active().unwrap().history.undo.len()
    }

    /// A display mark goes to the selected artboards in one undo step.
    #[test]
    fn a_display_mark_goes_to_the_selected_artboards_in_one_undo_step() {
        let mut panel = Panel::new(three_boards(&[0, 2]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        assert_eq!(panel.toggled("Show Center Mark"), Some(Mixed::Same(false)));
        for (at, name) in ["Show Center Mark", "Show Cross Hairs", "Show Video Safe Areas"].into_iter().enumerate() {
            panel.click(name);
            assert_eq!(undo_steps(&panel), undo + at + 1, "{name} is one undo step");
            assert_eq!(panel.toggled(name), Some(Mixed::Same(true)), "{name}");
        }
        let marks: Vec<_> = doc(&panel).artboards.iter().map(|a| (a.show_center_mark, a.show_cross_hairs, a.show_video_safe_areas)).collect();
        assert_eq!(marks, [(true, true, true), (false, false, false), (true, true, true)]);
        for _ in 0..3 {
            panel.app().run("edit.undo", json!({})).unwrap();
        }
        panel.frame();
        assert_eq!(doc(&panel), original);
        assert_eq!(panel.toggled("Show Center Mark"), Some(Mixed::Same(false)), "the check box follows Undo");
    }

    /// Settings that differ between the selected artboards show as mixed. A click on a mixed mark turns it on for all of
    /// them and changes no other setting; the active artboard's own ratio, typed, goes to all of them.
    #[test]
    fn settings_that_differ_show_as_mixed_and_a_change_makes_them_agree() {
        let mut app = three_boards(&[0, 2]);
        app.run("artboard.setProps", json!({"index": 2, "showCrossHairs": true, "videoRulerPixelAspectRatio": 1.5})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        assert_eq!(panel.toggled("Show Cross Hairs"), Some(Mixed::Mixed));
        assert_eq!(panel.toggled("Show Center Mark"), Some(Mixed::Same(false)));
        assert_eq!(panel.numeric_role(RATIO, Role::SPIN_BUTTON).and_then(|number| number.value), None, "the ratios differ");
        panel.click("Show Cross Hairs");
        let settings = |panel: &Panel| {
            doc(panel).artboards.iter().map(|a| (a.show_center_mark, a.show_cross_hairs, a.video_ruler_pixel_aspect_ratio)).collect::<Vec<_>>()
        };
        assert_eq!(settings(&panel), [(false, true, 1.0), (false, false, 1.0), (false, true, 1.5)]);
        let undo = undo_steps(&panel);
        panel.click_role(RATIO, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("1");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(settings(&panel), [(false, true, 1.0), (false, false, 1.0), (false, true, 1.0)]);
        assert_eq!(undo_steps(&panel), undo + 1);
    }

    /// The ratio waits for Enter, Escape drops it, and Enter on the value shown adds no undo step.
    #[test]
    fn the_video_ruler_ratio_commits_once_for_the_selected_artboards() {
        let mut panel = Panel::new(three_boards(&[0, 2]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let typed = crate::tests::regional_text("1.75");
        for key in [egui::Key::Escape, egui::Key::Enter] {
            panel.click_role(RATIO, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(&typed);
            assert_eq!(doc(&panel), original, "a typed ratio is a draft");
            panel.key(key, egui::Modifiers::NONE);
            if key == egui::Key::Escape {
                assert_eq!(doc(&panel), original);
                assert_eq!(undo_steps(&panel), undo);
            }
        }
        let ratios = |panel: &Panel| doc(panel).artboards.iter().map(|a| a.video_ruler_pixel_aspect_ratio).collect::<Vec<_>>();
        assert_eq!(ratios(&panel), [1.75, 1.0, 1.75]);
        assert_eq!(undo_steps(&panel), undo + 1);

        panel.click_role(RATIO, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&typed);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(undo_steps(&panel), undo + 1, "the value shown adds no undo step");
    }

    #[test]
    fn clicking_a_mark_also_commits_the_typed_ratio() {
        let mut panel = Panel::new(three_boards(&[0, 2]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let settings =
            |panel: &Panel| doc(panel).artboards.iter().map(|a| (a.video_ruler_pixel_aspect_ratio, a.show_cross_hairs)).collect::<Vec<_>>();
        panel.click_role(RATIO, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(&crate::tests::regional_text("1.75"));
        assert_eq!(doc(&panel), original);

        // The press commits the ratio. The release toggles the check box.
        panel.click("Show Cross Hairs");
        assert_eq!(settings(&panel), [(1.75, true), (1.0, false), (1.75, true)]);
        assert_eq!(undo_steps(&panel), undo + 2);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(settings(&panel), [(1.75, false), (1.0, false), (1.75, false)]);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(doc(&panel), original);
    }

    /// A ratio typed for the selected artboards is dropped when another becomes active or joins the selection, or when
    /// another document or the reverted one takes the panel.
    #[test]
    fn a_ratio_typed_before_the_selected_artboards_change_does_not_reach_another() {
        type Change = fn(&mut VectorcraftApp);
        let changes: [(&str, Change); 4] = [
            ("another artboard became active", |app| artboards::select(app, 1)),
            ("another artboard was selected too", |app| {
                app.session.set_tool_option("selected", &json!([0, 1]));
            }),
            ("File Revert", |app| {
                let uid = app.session.active().unwrap().uid;
                app.session.document_mut(uid).unwrap().reverts += 1;
            }),
            ("another document became active", |app| {
                app.run("document.activate", json!({"index": 0})).unwrap();
            }),
        ];
        let ratios = |panel: &Panel| -> Vec<f64> {
            let app = panel.app();
            app.session.documents().iter().flat_map(|st| st.doc.artboards.iter().map(|a| a.video_ruler_pixel_aspect_ratio)).collect()
        };
        let typed = crate::tests::regional_text("1.75");
        for (what, change) in changes {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            for _ in 0..2 {
                app.run("file.new", json!({"width": 200, "height": 100, "artboards": 2})).unwrap();
            }
            app.select_tool("artboard");
            artboards::select(&mut app, 0);
            let original_document = app.session.active_index().unwrap();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 900.0));
            let shown_ratio = panel.value_role(RATIO, Role::SPIN_BUTTON);
            panel.click_role(RATIO, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(&typed);
            assert!(panel.shows_value(&typed), "the field holds the draft");
            change(&mut panel.app());
            panel.frame();
            assert_eq!(panel.value_role(RATIO, Role::SPIN_BUTTON), shown_ratio, "{what}: the ratio field drops the draft");
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            if panel.app().session.active_index() != Some(original_document) {
                panel.app().run("document.activate", json!({"index": original_document})).unwrap();
                panel.frame();
                assert_eq!(panel.value_role(RATIO, Role::SPIN_BUTTON), shown_ratio, "the draft stays gone upon returning to the original document");
            }
            assert_eq!(ratios(&panel), [1.0; 4], "{what}");
        }
    }

    /// The Global check boxes set the application preferences without an undo step, and follow a change made elsewhere.
    #[test]
    fn the_global_check_boxes_set_the_preferences() {
        let mut panel = Panel::new(three_boards(&[0]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let prefs = |panel: &Panel| {
            let app = panel.app();
            (app.session.prefs.fade_region_outside_artboard, app.session.prefs.artboard_update_while_dragging)
        };
        assert_eq!(prefs(&panel), (true, true));
        panel.click("Fade Region Outside Artboard");
        assert_eq!(prefs(&panel), (false, true));
        panel.click("Update While Dragging");
        assert_eq!(prefs(&panel), (false, false));
        assert_eq!(doc(&panel), original);
        assert_eq!(undo_steps(&panel), undo);
        panel.app().run("prefs.set", json!({"values": {"fadeRegionOutsideArtboard": true}})).unwrap();
        panel.frame();
        assert_eq!(panel.toggled("Fade Region Outside Artboard"), Some(Mixed::Same(true)));
        assert_eq!(panel.toggled("Update While Dragging"), Some(Mixed::Same(false)));
    }

    /// Include Locked and Hidden, between Move and Scale Artwork with Artboard, sets the preference without an undo step
    /// and follows a change made elsewhere. It works while either of the two is on. While both are off it is dimmed and
    /// its description gives the reason.
    #[test]
    fn include_locked_and_hidden_sets_the_preference_while_the_art_moves_or_scales() {
        let name = "Include Locked and Hidden";
        let mut panel = Panel::new(three_boards(&[0]), draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        let on = |panel: &Panel| panel.app().session.prefs.move_locked_with_artboard;
        let [before, own, after] = ["Move Artwork with Artboard", name, "Scale Artwork with Artboard"].map(|n| panel.rect(n));
        assert!(before.bottom() <= own.top() + 0.5 && own.bottom() <= after.top() + 0.5, "{before:?} {own:?} {after:?}");
        assert_eq!(panel.toggled(name), Some(Mixed::Same(false)));
        panel.click(name);
        assert!(on(&panel));
        assert_eq!(panel.toggled(name), Some(Mixed::Same(true)));
        assert_eq!(doc(&panel), original);
        assert_eq!(undo_steps(&panel), undo);
        panel.app().run("prefs.set", json!({"key": "moveLockedWithArtboard", "value": false})).unwrap();
        panel.frame();
        assert_eq!(panel.toggled(name), Some(Mixed::Same(false)), "the box follows a change made elsewhere");

        let reason = "Turn on Move Artwork with Artboard or Scale Artwork with Artboard to use this option.";
        for (moves, scales) in [(true, false), (true, true), (false, true), (false, false)] {
            for (key, value) in [("moveArt", moves), ("scaleArt", scales)] {
                panel.app().run("tool.setOption", json!({"key": key, "value": value})).unwrap();
            }
            panel.frame();
            let (works, was) = (moves || scales, on(&panel));
            assert_eq!(panel.enabled(name), works, "move {moves}, scale {scales}");
            assert_eq!(panel.description(name).as_deref() == Some(reason), !works, "move {moves}, scale {scales}");
            panel.click(name);
            assert_eq!(on(&panel) != was, works, "a click with move {moves}, scale {scales}");
        }
    }

    /// The Convert to Artboards Offset under Global shows the preference in the General unit. A typed length is a draft
    /// until Enter, which sets the preference without an undo step, and the next Convert to Artboards uses it.
    #[test]
    fn the_convert_to_artboards_offset_sets_the_preference_in_the_general_unit() {
        const OFFSET: &str = "Convert to Artboards Offset:";
        let mut app = three_boards(&[0]);
        app.run("document.setUnits", json!({"units": "Millimeters"})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        let undo = undo_steps(&panel);
        let offset = |panel: &Panel| panel.app().session.prefs.convert_to_artboards_offset;
        assert!(panel.value_role(OFFSET, Role::SPIN_BUTTON).unwrap().ends_with("mm"));
        for (key, points) in [(egui::Key::Escape, 0.0), (egui::Key::Enter, -72.0)] {
            panel.click_role(OFFSET, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(&crate::tests::regional_text("-25.4"));
            assert_eq!(offset(&panel), 0.0, "a typed offset is a draft");
            panel.key(key, egui::Modifiers::NONE);
            assert!((offset(&panel) - points).abs() < 1e-6, "{key:?}: {}", offset(&panel));
        }
        assert_eq!(undo_steps(&panel), undo);

        // A draft typed in one unit is dropped, not read in another, when the unit changes.
        panel.click_role(OFFSET, Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("10");
        panel.app().run("document.setUnits", json!({"units": "Inches"})).unwrap();
        panel.frame();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!((offset(&panel) + 72.0).abs() < 1e-6, "{}", offset(&panel));

        panel.app().run("shape.rectangle", json!({"x": 0, "y": 300, "width": 200, "height": 180})).unwrap();
        panel.app().run("artboard.convertToArtboards", json!({})).unwrap();
        let board = doc(&panel).artboards.last().unwrap().rect;
        assert!((board.width() - 56.0).abs() < 1e-6 && (board.height() - 36.0).abs() < 1e-6, "{board:?}");
    }

    /// The Preset menu fits each selected artboard to the art on it, and the active one to the selected art.
    #[test]
    fn the_preset_menu_fits_artboards_to_art() {
        let mut app = three_boards(&[0]);
        let art = |app: &mut VectorcraftApp, x: f64| {
            app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap();
            app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
        };
        art(&mut app, 10.0);
        let third = app.session.active().unwrap().doc.artboards[2].rect;
        art(&mut app, third.x0 + 5.0);
        app.session.execute("select.none", &json!({})).unwrap();
        app.session.set_tool_option("selected", &json!([0, 2]));
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        panel.click("Custom");
        assert!(!panel.menu_item_enabled("Fit to Selected Art"), "nothing is selected");
        panel.click_menu_item("Fit to Artwork Bounds");
        let rect = craft_geom::Rect::new;
        let boards = |panel: &Panel| doc(panel).artboards.iter().map(|a| a.rect).collect::<Vec<_>>();
        let (first, last) = (rect(10.0, 10.0, 40.0, 30.0), rect(third.x0 + 5.0, 10.0, third.x0 + 35.0, 30.0));
        assert_eq!(boards(&panel), [first, original.artboards[1].rect, last]);
        assert_eq!(undo_steps(&panel), undo + 1);

        panel.app().session.execute("select.all", &json!({})).unwrap();
        artboards::select(&mut panel.app(), 1);
        panel.frame();
        panel.click("Custom");
        panel.click_menu_item("Fit to Selected Art");
        assert_eq!(boards(&panel), [first, first.union(last), last], "only the active artboard fits the selection");
    }

    /// The Control bar's Preset menu fits the active artboard too.
    #[test]
    fn the_control_bar_preset_menu_fits_the_active_artboard() {
        let mut app = three_boards(&[0]);
        artboards::select(&mut app, 1);
        app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        app.session.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let mut panel = Panel::new(app, |app, ui| {
            artboards::control_bar(app, ui, true, false);
        });
        panel.room(egui::vec2(1000.0, 500.0));
        let original = doc(&panel);
        panel.click("Custom");
        panel.click_menu_item("Fit to Selected Art");
        let boards: Vec<_> = doc(&panel).artboards.iter().map(|a| a.rect).collect();
        assert_eq!(boards, [original.artboards[0].rect, craft_geom::Rect::new(10.0, 10.0, 40.0, 30.0), original.artboards[2].rect]);
    }

    /// A fit the engine refuses changes nothing, and the status bar says why: no artwork for Fit to Artwork Bounds, and
    /// a locked active artboard for Fit to Selected Art.
    #[test]
    fn a_refused_fit_reports_the_reason() {
        for (item, reason) in [("Fit to Artwork Bounds", "no artwork"), ("Fit to Selected Art", "locked")] {
            let mut app = three_boards(&[0]);
            if reason == "locked" {
                // On the second artboard: locking the first deselects the art on it.
                let x = app.session.active().unwrap().doc.artboards[1].rect.x0 + 10.0;
                app.session.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap();
                app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
            }
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(800.0, 900.0));
            let (original, undo) = (doc(&panel), undo_steps(&panel));
            panel.app().ui.status.clear();
            panel.click("Custom");
            panel.click_menu_item(item);
            assert_eq!(doc(&panel), original, "{item}");
            assert_eq!(undo_steps(&panel), undo, "{item}");
            assert!(panel.app().ui.status.contains(reason), "{item}: {}", panel.app().ui.status);
        }
    }

    #[test]
    fn a_refused_orientation_change_reports_the_reason() {
        let mut app = three_boards(&[0]);
        app.run("artboard.setProps", json!({"index": 0, "locked": true})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        let (original, undo) = (doc(&panel), undo_steps(&panel));
        panel.app().ui.status.clear();
        panel.click("Portrait");
        assert_eq!(doc(&panel), original);
        assert_eq!(undo_steps(&panel), undo);
        assert!(panel.app().ui.status.contains("locked"), "{}", panel.app().ui.status);
    }

    /// At the narrowest panel, at 1 and 2 pixels per point (UI Scaling 100% and 200% on a standard display), every label
    /// is whole, the controls stay in the panel and the rows run down it in the dialog's order.
    #[test]
    fn the_artboard_options_fit_the_narrowest_panel() {
        let width = crate::panel_docking::PANEL_MIN_WIDTH;
        for scale in [1.0, 2.0] {
            let mut panel = Panel::new(three_boards(&[0]), draw);
            panel.room(egui::vec2(width, 1200.0));
            panel.paint_at(scale);
            let checks = ["Show Center Mark", "Show Cross Hairs", "Show Video Safe Areas"];
            let global = ["Fade Region Outside Artboard", "Update While Dragging"];
            let art = ["Move Artwork with Artboard", "Include Locked and Hidden", "Scale Artwork with Artboard"];
            panel.assert_whole(&art, width);
            panel.assert_whole(&checks, width);
            panel.assert_whole(&global, width);
            panel.assert_whole(&["Guide Label:", RATIO], width);
            let mut rows: Vec<_> = art.iter().chain(&checks).map(|name| (*name, panel.rect_role(name, Role::CHECK_BOX))).collect();
            rows.push((RATIO, panel.rect_role(RATIO, Role::SPIN_BUTTON)));
            rows.extend(global.iter().map(|name| (*name, panel.rect_role(name, Role::CHECK_BOX))));
            for (name, rect) in &rows {
                assert!(rect.left() >= 0.0 && rect.right() <= width + 0.5, "{name} at scale {scale} stays in the panel: {rect:?}");
            }
            for pair in rows.windows(2) {
                assert!(pair[0].1.bottom() <= pair[1].1.top() + 0.5, "at scale {scale} the rows do not overlap: {pair:?}");
            }
        }
    }
}
