//! The Artboard Properties Guide Label: the Artboard Options color choices, applied to the selected artboards.

use craft::color_ui::ui::{ChosenColor, ColorChoice, ColorPickerDialog, NamedColor};
use craft::theme::Srgba;
use craft::ui::contract::ShowContainer as _;
use craft::ui::dialog::DialogId;
use craft::ui::form::Field;
use craft::ui::runtime::requests::ColorRequest;
use egui::Ui;
use serde_json::json;
use vectorcraft_doc::{LAYER_COLORS, LayerColor};

use crate::VectorcraftApp;
use crate::panels::artboards;

/// The open Color Picker and the artboards it was opened for, identified by document and stable artboard ids.
pub(crate) struct Pick {
    id: DialogId,
    document: (u64, u64, u64, u64),
    boards: Vec<u32>,
}

fn srgba([r, g, b]: [u8; 3]) -> Srgba {
    Srgba::rgb(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0)
}

fn set(app: &mut VectorcraftApp, indices: &[usize], color: Option<LayerColor>) {
    let label = color.map(LayerColor::label_text);
    if let Err(e) = artboards::set_props(app, indices, json!({}), |index, _| Some(json!({"index": index, "guideLabel": label}))) {
        app.status(e);
    }
}

/// The shared color choice shows the current guide label, including None, and commits named or custom selections.
pub(crate) fn row(app: &mut VectorcraftApp, ui: &mut Ui, index: usize, current: Option<LayerColor>) {
    let named: Vec<_> = std::iter::once(NamedColor::new("none", tl!("None"), None))
        .chain(LAYER_COLORS.iter().enumerate().map(|(i, (name, rgb))| NamedColor::new(i.to_string(), tl!(*name), Some(srgba(*rgb)))))
        .collect();
    let (chosen, custom) = match current {
        None => (ChosenColor::Named("none".into()), None),
        Some(LayerColor::Preset(i)) => (ChosenColor::Named(i.to_string()), None),
        Some(LayerColor::Custom(rgb)) => (ChosenColor::Custom, Some(srgba(rgb))),
    };
    let mut choice = None;
    let mut request = None;
    Field::new(tl!("Guide Label:")).show(ui, |ui, _| {
        let output = ColorChoice::new(tl!("Guide Label:"), &chosen).named(named.iter().cloned()).custom(custom).show(ui);
        choice = output.chosen;
        request = output.pick_color;
    });
    if let Some(choice) = choice {
        let label = match choice {
            ChosenColor::Named(id) => id.parse::<u8>().ok().map(LayerColor::Preset),
            ChosenColor::Custom => current,
            _ => return,
        };
        let indices = artboards::renamed_with(app, index);
        set(app, &indices, label);
    }
    if let Some(request) = request {
        let indices = artboards::renamed_with(app, index);
        open(app, &indices, request);
    }
}

/// Like the Dimension Properties picker, this is a committed color choice. The artboard label is screen RGB.
fn open(app: &mut VectorcraftApp, indices: &[usize], mut request: ColorRequest) {
    let Some(st) = app.session.active() else { return };
    let Some(boards) = indices.iter().map(|&index| st.doc.artboards.get(index).map(|board| board.id)).collect::<Option<Vec<_>>>() else { return };
    let document = (st.uid, st.reverts, st.history_restores, st.rollbacks);
    let Some(dialogs) = app.dialogs() else { return };
    request.key = "artboardGuideLabel".into();
    let dialog = ColorPickerDialog::from_request(request).swatch_view(super::color_picker::swatch_view(app));
    let id = dialogs.with(|host| host.open(dialog));
    app.object_dialogs.artboard_guide_label = Some(Pick { id, document, boards });
}

/// Resolve the captured artboard ids at confirmation. Changing the active document or restoring its contents
/// retires the choice; deleting a target also cancels the entire edit.
pub(crate) fn pump(app: &mut VectorcraftApp, _: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some(pick) = &app.object_dialogs.artboard_guide_label else { return };
    let Some(answer) = dialogs.with(|host| host.take_by_id::<ColorPickerDialog>(pick.id)) else { return };
    let Some(pick) = app.object_dialogs.artboard_guide_label.take() else { return };
    let Some(answer) = answer.ok() else { return };
    let Some(st) = app.session.active().filter(|st| (st.uid, st.reverts, st.history_restores, st.rollbacks) == pick.document) else {
        app.status(tl!("The active document changed while the Color Picker was open"));
        return;
    };
    let Some(indices) = pick.boards.iter().map(|id| st.doc.artboards.iter().position(|board| board.id == *id)).collect::<Option<Vec<_>>>() else {
        app.status(tl!("This artboard was removed."));
        return;
    };
    let picked = answer.picked.color;
    let rgb = [picked.r, picked.g, picked.b].map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
    set(app, &indices, Some(LayerColor::Custom(rgb)));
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

    fn labels(panel: &Panel) -> Vec<Option<LayerColor>> {
        panel.app().session.active().unwrap().doc.artboards.iter().map(|board| board.guide_label).collect()
    }

    #[test]
    fn properties_guide_label_commits_to_the_selected_artboards() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100, "artboards": 3, "colorMode": "rgb"})).unwrap();
        app.select_tool("artboard");
        artboards::select(&mut app, 0);
        app.session.set_tool_option("selected", &json!([0, 2]));
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(800.0, 900.0));
        assert_eq!(artboards::picked(&panel.app(), 3), vec![0, 2]);
        let undo = panel.app().session.active().unwrap().history.undo.len();

        panel.click_role("Guide Label:", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(labels(&panel), vec![None; 3]);
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(labels(&panel), vec![None; 3]);

        panel.click_role("Guide Label:", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        let redrawn = Some(LayerColor::Preset(0));
        assert_eq!(labels(&panel), vec![redrawn, None, redrawn]);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);

        panel.click_role("Guide Label:", Role::COMBO_BOX);
        panel.key(egui::Key::End, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        let id = panel.app().object_dialogs.artboard_guide_label.as_ref().unwrap().id;
        let ctx = panel.ctx().clone();
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(&ctx, id, "color", json!("#123456"))).unwrap();
        panel.app().session.set_tool_option("selected", &json!([1]));
        assert!(dialogs.with(|host| host.confirm_by_id(&ctx, id)));
        pump(&mut panel.app(), &ctx);
        let custom = Some(LayerColor::Custom([18, 52, 86]));
        assert_eq!(labels(&panel), vec![custom, None, custom]);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 2);
        assert!(panel.app().session.active().unwrap().doc.artboards.iter().all(|board| board.color.is_none()));
    }
}
