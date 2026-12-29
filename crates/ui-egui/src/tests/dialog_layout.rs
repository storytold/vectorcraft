//! Where the parameter dialogs draw their rows: option rows stand beside or under the choice they belong to, and
//! every check box and picker shows its name.

use egui::{Pos2, Rect};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../tests/support/tests/dialog_layout.rs");

/// Tiling disables Gutter together with Copies per Sheet and preserves the grid setting.
#[test]
fn print_gutter_follows_copies_per_sheet_and_scaling() {
    let mut h = window();
    crate::menus::invoke(h.state_mut(), "file.print", json!({}));
    for _ in 0..6 {
        step(&mut h);
    }
    let ctx = h.ctx.clone();
    for (scaling, copies_per_sheet, enabled) in [("none", None, false), ("none", Some(true), true), ("tileFull", None, false), ("none", None, true)] {
        let dialogs = h.state_mut().dialogs().expect("the Print dialog is open");
        dialogs.with(|host| {
            let id = craft::automation::dialogs::dialog_id(host, &json!({"dialog": "top"})).unwrap();
            let mut settings = vec![("scaling".into(), json!(scaling))];
            if let Some(copies_per_sheet) = copies_per_sheet {
                settings.push(("copiesPerSheet".into(), json!(copies_per_sheet)));
            }
            host.set_json_fields(&ctx, id, &settings).unwrap();
        });
        step(&mut h);
        let input = h
            .query_all_by_role(egui::accesskit::Role::SpinButton)
            .find(|node| node.accesskit_node().label().is_some_and(|label| label.trim_end_matches(':') == "Gutter"))
            .expect("the Gutter input");
        assert_eq!(!input.accesskit_node().is_disabled(), enabled, "Gutter availability with {scaling} scaling");
    }
}

/// The Range edit follows the artboard switch and keeps its text while the switch is off.
#[test]
fn artboard_range_follows_its_artboard_switch() {
    use crate::dialogs::{save_options, svg_options};
    use vectorcraft_engine::cmd::fileio;

    for (format, switch, all) in [
        ("png", "useArtboards", "all"),
        ("svg", "useArtboards", "allArtboards"),
        ("eps", "useArtboards", "all"),
        ("vectorcraft", "separateArtboards", "all"),
    ] {
        let mut h = window();
        match format {
            "png" => crate::dialogs::open_export_as(h.state_mut(), Some(format), &json!({})),
            "svg" => svg_options::open(h.state_mut(), svg_options::Mode::Export, Some("/tmp/out.svg")),
            _ => {
                save_options::open(h.state_mut(), "file.saveAs", fileio::format(format).unwrap(), "/tmp/out", false);
            }
        }
        for _ in 0..6 {
            step(&mut h);
        }
        let ctx = h.ctx.clone();
        for (index, use_artboards) in [true, false, true].into_iter().enumerate() {
            let dialogs = h.state_mut().dialogs().expect("the options dialog is open");
            dialogs.with(|host| {
                let id = craft::automation::dialogs::dialog_id(host, &json!({"dialog": "top"})).unwrap();
                let mut values = vec![(switch.to_string(), json!(use_artboards))];
                if index == 0 {
                    values.extend([(all.to_string(), json!("false")), ("range".to_string(), json!("1"))]);
                }
                host.set_json_fields(&ctx, id, &values).unwrap();
            });
            step(&mut h);
            let input = h
                .query_all_by_role(egui::accesskit::Role::TextInput)
                .find(|node| node.accesskit_node().label().is_some_and(|label| label.trim_end_matches(':') == "Range"))
                .expect("the artboard Range input");
            assert_eq!(!input.accesskit_node().is_disabled(), use_artboards, "{format}: the Range edit follows the artboard switch");
            assert_eq!(input.accesskit_node().value().as_deref(), Some("1"), "{format}: the Range text is retained");
        }
    }
}
