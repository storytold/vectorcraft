//! The icons that tool plug-ins draw themselves (`iconSvg` in a manifest), as the interface shows
//! them. Each goes by its tool's id, and `crate::app::root_env` hands the installed ones to the
//! framework with the other values of a frame.
//!
//! A drawing names its colors ([`IconColor`]), and this module gives each name one shade for each
//! brightness of the interface ([`shade`]).

use std::sync::{Arc, Mutex};

use craft::ui::style::{AddedIcon, AddedIcons};
use vectorcraft_plugins::tool_icon::{IconColor, ToolIcon};
use vectorcraft_plugins::{Kind, registry};

use crate::theme::Brightness;

/// The shade (`0xRRGGBB`) of `color` on an interface of `brightness`. Each has at least the 3:1
/// contrast that WCAG 2.2 asks of graphics
/// (<https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html>) on every background an
/// icon has at that brightness.
pub(crate) const fn shade(color: IconColor, brightness: Brightness) -> u32 {
    let [dark, medium_dark, medium_light, light] = match color {
        IconColor::Red => [0xfea6a0, 0xfdc8c9, 0xac011a, 0xac011a],
        IconColor::Orange => [0xfead55, 0xffcd9c, 0x8d3d00, 0xa74a04],
        IconColor::Yellow => [0xfdd506, 0xfdd506, 0x6b550a, 0x746b17],
        IconColor::Green => [0x06da76, 0x1af486, 0x115702, 0x115702],
        IconColor::Teal => [0x52f0fd, 0x52f0fd, 0x05605a, 0x0d736a],
        IconColor::Blue => [0x82c5fd, 0xb3d9fe, 0x0256a9, 0x0256a9],
        IconColor::Purple => [0xd0affe, 0xedc7ff, 0x90108b, 0x90108b],
    };
    match brightness {
        Brightness::Dark => dark,
        Brightness::MediumDark => medium_dark,
        Brightness::MediumLight => medium_light,
        Brightness::Light => light,
    }
}

/// What a tool shows when its drawing passed the check at installation and can't be drawn.
const PLACEHOLDER: &str =
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="4" y="4" width="16" height="16"/></svg>"#;

/// The icons the installed tool plug-ins draw themselves, in the shades for `brightness`. They are
/// read again only after a plug-in was installed or removed or the brightness changed, so a frame
/// gets the same allocation as the one before.
pub(crate) fn installed(brightness: Brightness) -> Arc<AddedIcons> {
    static LAST: Mutex<Option<(u64, Brightness, Arc<AddedIcons>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    // Read before the list: a plug-in installed in between changes it again, and the next frame reads the list anew.
    let revision = registry::revision();
    if let Some((of, at, icons)) = last.as_ref()
        && (*of, *at) == (revision, brightness)
    {
        return Arc::clone(icons);
    }
    let icons = Arc::new(AddedIcons::new(registry::list().iter().filter_map(|p| {
        let m = p.manifest();
        let svg = m.icon_svg.as_deref().filter(|_| m.kind == Kind::Tool)?;
        let id = vectorcraft_tools::plugin_tool::tool_id(&m.id);
        added(id, svg, brightness)
            .or_else(|e| {
                log::warn!("the icon of plug-in {} can't be drawn: {e}", m.id);
                added(id, PLACEHOLDER, brightness)
            })
            .ok()
    })));
    *last = Some((revision, brightness, Arc::clone(&icons)));
    icons
}

/// The drawing `svg` as the icon `id`, in the shades for `brightness`. A part of the interface that
/// is in the other mode takes the shades for Dark or Light.
fn added(id: &str, svg: &str, brightness: Brightness) -> Result<AddedIcon, String> {
    let icon = ToolIcon::parse(svg).map_err(|e| e.to_string())?;
    let drawn = |at| icon.to_svg(|color| shade(color, at));
    let (dark, light) = match brightness {
        Brightness::Dark | Brightness::MediumDark => (brightness, Brightness::Light),
        Brightness::MediumLight | Brightness::Light => (Brightness::Dark, brightness),
    };
    AddedIcon::new(id, &drawn(dark), &drawn(light))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft::theme::{Rgba, Tokens, contrast_ratio, over};
    use craft::ui::runtime::env::Env;
    use craft::ui::testing::Fixture;
    use serde_json::json;
    use vectorcraft_engine::Prefs;

    use super::*;
    use crate::icons::ToolIcons;
    use crate::theme::{Accent, Scheme};

    /// The tokens the interface has under `prefs`.
    fn tokens(prefs: &Prefs) -> Arc<Tokens> {
        let seen = Rc::new(RefCell::new(None));
        let seen_in = Rc::clone(&seen);
        let mut fixture = Fixture::new(move |ui| *seen_in.borrow_mut() = Some(Arc::clone(Env::of(ui).tokens.tokens())));
        fixture.root(crate::app::root_env(prefs, 1.0, None));
        fixture.frame(vec![]);
        seen.take().expect("the fixture drew a frame")
    }

    /// Every background a tool's icon stands on: the surfaces of the toolbars, menus, dialogs and
    /// cards, and on each of them the fills of a row or button that is hovered, pressed, selected
    /// or on. An icon on a solid accent fill is drawn in one ink instead.
    fn backgrounds(t: &Tokens) -> Vec<(String, Rgba)> {
        let (surface, state) = (&t.color.surface, &t.color.state);
        let grounds = [("panel", surface.panel), ("chrome", surface.chrome), ("raised", surface.raised), ("title", surface.title)];
        let fills = [
            ("rest", Rgba::TRANSPARENT),
            ("control", surface.control),
            ("hover", state.hover),
            ("pressed", state.pressed),
            ("selected", state.selected),
            ("selected and hovered", state.selected_hover),
            ("stripe", state.stripe),
            ("accent.soft", t.color.accent.soft),
        ];
        grounds.iter().flat_map(|(ground, g)| fills.iter().map(move |(fill, f)| (format!("{fill} on {ground}"), over(*f, *g)))).collect()
    }

    /// The four brightness levels in both color schemes with every accent, at both contrasts. The
    /// backgrounds come from the theme, so a change to it that hides a color fails here.
    #[test]
    fn every_color_reads_on_every_background_of_its_brightness() {
        let mut low = Vec::new();
        for brightness in Brightness::ALL {
            for (scheme, accents) in [(Scheme::Classic, &Accent::ALL[..1]), (Scheme::Modern, &Accent::ALL[..])] {
                for accent in accents {
                    for contrast in ["standard", "high"] {
                        let prefs = Prefs {
                            ui_brightness: brightness.id().into(),
                            ui_color_scheme: scheme.id().into(),
                            ui_accent: accent.id().into(),
                            ui_contrast: contrast.into(),
                            ..Default::default()
                        };
                        for (name, background) in backgrounds(&tokens(&prefs)) {
                            for color in IconColor::ALL {
                                let rgb = shade(color, brightness);
                                let ink = Rgba::rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
                                let ratio = contrast_ratio(ink, background);
                                if ratio < 3.0 {
                                    let (theme, accent) = (format!("{scheme:?} {brightness:?} {contrast}"), accent.id());
                                    low.push(format!("{} {ratio:.2} in {theme}, accent {accent}, {name}", color.name()));
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(low.is_empty(), "{} pairs under 3:1:\n{}", low.len(), low.join("\n"));
    }

    fn install(id: &str, extra: serde_json::Value) {
        use vectorcraft_plugins::permissions::{Grant, GrantToken};
        let mut manifest = json!({
            "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 8, "kind": "tool", "toolGroup": "rectangle", "permissions": ["ui.tool"],
        });
        for (key, value) in extra.as_object().unwrap() {
            manifest[key] = value.clone();
        }
        let module = wat::parse_str(vectorcraft_plugins::wat::tool(&manifest.to_string(), &[("down", "{}")])).unwrap();
        let plugin = vectorcraft_plugins::Plugin::load(&module, Default::default()).unwrap();
        let grant = Grant { id: plugin.id().into(), hash: plugin.hash().into(), permissions: plugin.manifest().permissions() };
        registry::grant(GrantToken::after_engine_approval(grant));
        registry::install(plugin).unwrap();
    }

    /// Both icon sets show a tool's own drawing under the tool's id, the root of a frame holds the
    /// drawing in the shades for the brightness, and a version without one shows the named icon again.
    #[test]
    fn a_tool_shows_the_icon_its_plugin_draws() {
        const ID: &str = "plugin.icons.own";
        let drawing = |color: &str| format!(r#"<svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="{color}"/></svg>"#);
        let shown = |brightness: Brightness| {
            let root = crate::app::root_env(&Prefs { ui_brightness: brightness.id().into(), ..Default::default() }, 1.0, None);
            let own = root.loaded_added_icons().iter().find(|icon| icon.name() == ID).cloned();
            (ToolIcons::Classic.of_tool(ID), ToolIcons::Current.of_tool(ID), own)
        };
        let expected = |color: &str, brightness| Some(added(ID, &drawing(color), brightness).unwrap());
        install("icons.own", json!({"icon": "star", "iconSvg": drawing("teal")}));
        assert_eq!(shown(Brightness::Dark), (ID, ID, expected("teal", Brightness::Dark)));
        install("icons.own", json!({"icon": "star", "iconSvg": drawing("red")}));
        for brightness in Brightness::ALL {
            assert_eq!(shown(brightness).2, expected("red", brightness), "a replaced plug-in's new drawing in {brightness:?}");
        }
        assert_ne!(expected("red", Brightness::Dark), expected("red", Brightness::MediumDark));
        assert_ne!(expected("red", Brightness::Dark), expected("teal", Brightness::Dark));
        install("icons.own", json!({"icon": "star"}));
        assert_eq!(shown(Brightness::Dark), ("star", "star", None));
        added(ID, PLACEHOLDER, Brightness::Dark).expect("the placeholder can be drawn");
    }
}
