use super::*;

#[test]
fn desktop_shell_reports_the_backend_selected_for_docking() {
    let wayland = desktop_shell_info(Backend::Wayland, false);
    assert_eq!(wayland.backend, Backend::Wayland);
    assert!(!wayland.window_positions(), "native Wayland keeps palettes inside the window");

    for (detected, force_x11) in [(Backend::Wayland, true), (Backend::X11, false)] {
        let x11 = desktop_shell_info(detected, force_x11);
        assert_eq!(x11.backend, Backend::X11);
        assert!(x11.window_positions(), "X11 and XWayland can place native palettes");
    }
}

#[test]
fn desktop_titlebar_at_start_respects_the_saved_opt_in() {
    use craft::host::target::{Os, Runtime, WindowKind};
    use craft::window::policy::{Desktop, DesktopKind, Frame, decide};
    use serde_json::json;

    for (backend, kind, ssd, desktop_default) in [
        (Backend::X11, DesktopKind::Gnome, None, true),
        (Backend::Wayland, DesktopKind::Gnome, Some(false), false),
        (Backend::Wayland, DesktopKind::Kde, Some(true), true),
        (Backend::Wayland, DesktopKind::Tiling, Some(true), true),
    ] {
        let desktop = Desktop { kind, ssd, gtk_theme: None, icon_theme: None };
        let choose = |saved: &serde_json::Value, env| {
            window_frame::startup_titlebar(
                backend,
                true,
                |key| saved.get(key).cloned(),
                |_| None,
                |pref| decide(Os::Linux, Runtime::Native, backend, &desktop, WindowKind::Main, pref, env),
            )
        };
        let (default, desktop_keeps_frame) = choose(&json!({}), None);
        assert_eq!(matches!(default.frame, Frame::Native), desktop_default, "{desktop:?}");
        assert_eq!(desktop_keeps_frame, desktop_default, "{desktop:?}");

        let (opted_in, _) = choose(&json!({"appTitleBar": true}), None);
        assert!(matches!(opted_in.frame, Frame::Integrated(_)), "{desktop:?}");
        assert_eq!(opted_in.overridden, None, "the preference is not an environment override");

        let (system, _) = choose(&json!({"systemTitleBar": true, "appTitleBar": true}), None);
        assert_eq!(system.frame, Frame::Native, "{desktop:?}");
        let (forced_app, _) = choose(&json!({"systemTitleBar": true}), Some("app"));
        assert!(matches!(forced_app.frame, Frame::Integrated(_)), "{desktop:?}");
        assert_eq!(forced_app.overridden, Some(true));
        let (forced_desktop, _) = choose(&json!({"appTitleBar": true}), Some("desktop"));
        assert_eq!(forced_desktop.frame, Frame::Native, "{desktop:?}");
        assert_eq!(forced_desktop.overridden, Some(false));
        let (unknown_override, _) = choose(&json!({"appTitleBar": "invalid"}), Some("unknown"));
        assert_eq!(unknown_override, default, "invalid values fall back to the saved default");
    }
}

#[test]
fn desktop_titlebar_opt_in_keeps_caption_overrides_on_tiling_desktops() {
    use craft::host::target::{Os, Runtime, WindowKind};
    use craft::window::Button;
    use craft::window::policy::{CaptionFamily, Desktop, DesktopKind, Frame, decide};

    let backend = Backend::Wayland;
    let desktop = Desktop { kind: DesktopKind::Tiling, ssd: Some(true), gtk_theme: None, icon_theme: None };
    let (decision, _) = window_frame::startup_titlebar(
        backend,
        true,
        |key| (key == "appTitleBar").then_some(serde_json::Value::Bool(true)),
        |key| match key {
            "VECTORCRAFT_CAPTION_STYLE" => Some("breeze".into()),
            "CRAFT_CAPTION_STYLE" => Some("windows".into()),
            "CRAFT_CAPTION_LAYOUT" => Some("close:maximize,minimize".into()),
            _ => None,
        },
        |pref| decide(Os::Linux, Runtime::Native, backend, &desktop, WindowKind::Main, pref, None),
    );
    let Frame::Integrated(captions) = decision.frame else { panic!("the saved opt-in draws the title bar") };
    assert_eq!(captions.family, CaptionFamily::Breeze);
    assert_eq!(captions.layout.left, [Button::Close]);
    assert_eq!(captions.layout.right, [Button::Maximize, Button::Minimize]);
    assert_eq!(decision.overridden, None);
}

#[cfg(target_os = "linux")]
#[test]
fn saved_titlebar_layout_survives_focus_and_follows_desktop_without_an_override() {
    const CHILD: &str = "VECTORCRAFT_TITLEBAR_LAYOUT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let config = tempfile::tempdir().unwrap();
        std::fs::create_dir(config.path().join("gtk-3.0")).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::saved_titlebar_layout_survives_focus_and_follows_desktop_without_an_override", "--nocapture"])
            .env(CHILD, "1")
            .env("XDG_CONFIG_HOME", config.path())
            .env_remove("VECTORCRAFT_CAPTION_LAYOUT")
            .env_remove("CRAFT_CAPTION_LAYOUT")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    use craft::host::target::{Os, Runtime, WindowKind};
    use craft::ui::runtime::windows::WindowHost;
    use craft::window::Layout;
    use craft::window::policy::{Desktop, DesktopKind, Frame, decide};

    let settings = std::path::PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("gtk-3.0/settings.ini");
    let initial = "close:maximize,minimize";
    let changed = "maximize:minimize,close";
    for (app, shared, explicit) in [
        (Some("minimize,maximize:close"), Some(initial), Some("minimize,maximize:close")),
        (None, Some("minimize:close"), Some("minimize:close")),
        (Some(initial), None, Some(initial)),
        (None, None, None),
        (Some("invalid"), Some("minimize:close"), None),
        (Some(""), None, None),
        (None, Some("invalid"), None),
    ] {
        std::fs::write(&settings, format!("[Settings]\ngtk-decoration-layout={initial}\n")).unwrap();
        let read_env = |key: &str| match key {
            "VECTORCRAFT_CAPTION_STYLE" => Some("breeze".into()),
            "VECTORCRAFT_CAPTION_LAYOUT" => app.map(str::to_owned),
            "CRAFT_CAPTION_LAYOUT" => shared.map(str::to_owned),
            _ => None,
        };
        let backend = Backend::Wayland;
        let desktop = Desktop { kind: DesktopKind::Tiling, ssd: Some(true), gtk_theme: None, icon_theme: None };
        let (decision, _) = window_frame::startup_titlebar(
            backend,
            true,
            |key| (key == "appTitleBar").then_some(serde_json::Value::Bool(true)),
            read_env,
            |pref| decide(Os::Linux, Runtime::Native, backend, &desktop, WindowKind::Main, pref, None),
        );
        let Frame::Integrated(captions) = &decision.frame else { panic!("the saved opt-in draws the title bar") };
        assert_eq!(captions.layout, Layout::parse(explicit.unwrap_or(initial)), "startup: {app:?}, {shared:?}");
        assert_eq!(decision.overridden, None);
        let family = captions.family;
        let ctx = egui::Context::default();
        let spec = main_window_spec(desktop_shell_info(backend, false), Arc::new(craft::window::system::NoWindows), |_| Ok(())).frame(decision);
        craft::ui::install(&ctx, spec).unwrap();
        window_frame::install_caption_layout(&ctx, read_env);
        let host = WindowHost::of(&ctx);
        let frame = |focused| {
            let mut raw = egui::RawInput { focused, ..Default::default() };
            raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().focused = Some(focused);
            raw.events.push(egui::Event::WindowFocused(focused));
            window_frame::caption_layout_input(&ctx, &mut raw);
            let mut output = ctx.run_ui(raw, |_| {});
            output.textures_delta.clear();
        };
        frame(true);
        assert!(matches!(host.frame(), Frame::Integrated(c) if c.layout == Layout::parse(explicit.unwrap_or(initial))));
        frame(false);
        std::fs::write(&settings, format!("[Settings]\ngtk-decoration-layout={changed}\n")).unwrap();
        frame(false);
        assert!(
            matches!(host.frame(), Frame::Integrated(c) if c.layout == Layout::parse(explicit.unwrap_or(initial))),
            "no refresh without focus gain"
        );
        frame(true);
        let Frame::Integrated(captions) = host.frame() else { panic!("focus keeps the integrated frame") };
        assert_eq!(captions.layout, Layout::parse(explicit.unwrap_or(changed)), "focus: {app:?}, {shared:?}");
        assert_eq!(captions.family, family, "a layout override keeps the caption style");
        let mut hidden = egui::RawInput { focused: false, ..Default::default() };
        let root = hidden.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        // Keep viewport focus unknown to exercise the raw focus fallback without a UI pass.
        root.minimized = Some(true);
        window_frame::caption_layout_input(&ctx, &mut hidden);
        let _ = ctx.run_logic(&hidden, |_| {});
        std::fs::remove_file(&settings).unwrap();
        frame(true);
        let expected = explicit.map(Layout::parse).unwrap_or_default();
        assert!(
            matches!(host.frame(), Frame::Integrated(c) if c.layout == expected),
            "focus after a hidden frame with missing settings: {app:?}, {shared:?}"
        );
        let child = egui::ViewportId::from_hash_of("caption-layout-child");
        std::fs::write(&settings, format!("[Settings]\ngtk-decoration-layout={initial}\n")).unwrap();
        let mut raw = egui::RawInput { viewport_id: child, focused: false, ..Default::default() };
        raw.viewports.insert(child, egui::ViewportInfo { parent: Some(egui::ViewportId::ROOT), ..Default::default() });
        window_frame::caption_layout_input(&ctx, &mut raw);
        let mut output = ctx.run_ui(raw, |_| {});
        output.textures_delta.clear();
        frame(true);
        assert!(matches!(host.frame(), Frame::Integrated(c) if c.layout == expected && c.family == family), "a child pass keeps the root captions");
        assert!(host.set_root_frame(craft::window::policy::Decision { frame: Frame::Native, overridden: Some(false), desktop }));
        frame(false);
        frame(true);
        assert_eq!(host.frame(), Frame::Native, "the layout override never enables an integrated frame");
    }
}

/// The main window's install spec hands each link the app opens to the link opener once: Help › Discord reaches it,
/// and the window integration does not get the same request as well.
#[test]
fn help_links_open_through_the_main_windows_link_opener() {
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&opened);
    let spec = main_window_spec(desktop_shell_info(Backend::X11, false), Arc::new(craft::window::system::NoWindows), move |url: &str| {
        seen.lock().unwrap().push(url.to_owned());
        Ok(())
    });
    let mut frames = craft::ui::testing::Frames::uninstalled();
    craft::ui::install(&frames.ctx, spec).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    frames.idle(2, |ui| app.tick(ui.ctx()));

    app.open_link("help.discord");
    frames.idle(2, |ui| app.tick(ui.ctx()));
    assert_eq!(*opened.lock().unwrap(), ["https://discord.gg/artcraft"], "the opener gets the link once");
    assert!(frames.opened().is_empty(), "the integration is not asked to open it too");
}

/// winit converts the position a window moves to at the scale of the display the window opened on. A main window saved
/// on a scale 1 display beside a scale 2 primary, where a new window opens on macOS, lands at its saved desktop position
/// on macOS and at its saved desktop pixels elsewhere, with its saved size and maximized state. A window with no saved
/// position does not move.
#[test]
fn a_saved_window_moves_to_its_desktop_position_whatever_the_scale_of_the_display_it_opened_on() {
    use craft::behavior::placement::Placement;
    use craft::host::target::Os;
    let opened_on = 2.0;
    // On the scale 1 display right of the primary, maximized there, and on the primary itself.
    for (at, scale, maximized, points) in [([2200, 100], 1.0, true, [2200.0, 100.0]), ([400, 200], 2.0, false, [200.0, 100.0])] {
        let mut saved = Placement::new([1200.0, 800.0], scale);
        saved.position_px = Some(at);
        saved.maximized = maximized;
        let mut store = Store::in_memory();
        store.set(craft::window::restore::MAIN, &saved);
        let plan = |os| restore_plan(opened_on as f32, &[], None, &store, None, false, os);
        let mac = plan(Os::Mac);
        assert_eq!(mac.position.map(|p| p.to_logical::<f64>(opened_on)).map(|p| [p.x, p.y]), Some(points), "macOS, saved at {at:?}");
        assert_eq!((mac.size, mac.maximized), ([1200.0, 800.0], maximized), "macOS, saved at {at:?}");
        for os in [Os::Windows, Os::Linux] {
            let pixels = plan(os).position.map(|p| p.to_physical::<i32>(opened_on));
            assert_eq!(pixels.map(|p| [p.x, p.y]), Some(at), "{os:?}, saved at {at:?} at scale {scale}");
        }
    }
    let unsaved = Placement::new([1200.0, 800.0], 1.0);
    assert!(outer_position(&unsaved, Os::Mac).is_none() && outer_position(&unsaved, Os::Windows).is_none());
}

/// The saved UI state of an old `ui.json`, as the legacy import reads it.
fn legacy_ui(bytes: &[u8]) -> Option<vectorcraft_ui_egui::UiState> {
    vectorcraft_ui_egui::parse_legacy(bytes).ok().map(|(settings, _)| settings.ui)
}

/// Shortcut overrides an earlier version saved still load: its spellings, `panel:` keys, a cleared
/// shortcut and an entry for a command this version lacks become a set of the user's.
#[test]
fn shortcut_overrides_from_an_earlier_version_load() {
    use serde_json::json;
    use vectorcraft_ui_egui::{keymap::stored_key, shortcut_editor};
    let mut raw = serde_json::to_value(vectorcraft_ui_egui::UiState::default()).unwrap();
    raw.as_object_mut().unwrap().remove("shortcut_sets");
    raw["shortcut_overrides"] = json!({
        "tool:pen": "Shift+9",
        "edit.preferences": "",
        "panel:layers": "Cmd+Alt+Shift+F7",
        "test.unknown": "Cmd+Alt+Shift+F9",
    });
    raw["shortcut_set"] = json!(shortcut_editor::LEGACY_PRESETS[0].0);
    let ui = legacy_ui(&serde_json::to_vec(&raw).unwrap()).unwrap().sanitized();
    let sets = &ui.shortcut_sets;
    assert!(!shortcut_editor::PRESETS.contains(&sets.active_name(&shortcut_editor::BUILTINS)), "the overrides are a set of the user's");
    let overrides = sets.active_overrides(&shortcut_editor::BUILTINS);
    let text = |key: &str| overrides.get(&stored_key(key)).map(|t| t.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(text("tool:pen"), Some(vec!["Shift+9"]));
    assert!(text("edit.preferences").is_none_or(|t| t.iter().all(|k| k.is_empty())), "cleared");
    assert_eq!(text("panel:layers"), Some(vec!["Cmd+Alt+Shift+F7"]));
    assert_eq!(text("test.unknown"), Some(vec!["Cmd+Alt+Shift+F9"]), "kept");
}

/// The command line's files wait for the choice about a stopped plug-in, so they open with the
/// plug-ins it loads; with no choice up they open at once.
#[test]
fn command_line_files_wait_for_the_choice_about_a_stopped_plug_in() {
    let temp = tempfile::Builder::new().prefix("vectorcraft-held-files-").tempdir().unwrap();
    let file = temp.path().join("a.svg");
    std::fs::write(&file, r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#).unwrap();
    let files = vec![file.to_string_lossy().into_owned()];
    // The files the app reads to open them.
    let read = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let reads = read.clone();
    let services = vectorcraft_ui_egui::Services {
        read: Some(Box::new(move |p: &str| {
            reads.borrow_mut().push(p.to_owned());
            std::fs::read(p).map_err(|e| e.to_string())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
    let held = serde_json::json!({"id": "test.held", "name": "Held"});
    app.ui.stopped_plugin = Some(serde_json::json!({"item": held, "items": [held]}));
    assert_eq!(open_or_hold(&mut app, files.clone()), files, "held while the choice is up");
    assert!(read.borrow().is_empty(), "nothing opened before the choice");
    app.ui.stopped_plugin = None;
    assert!(open_or_hold(&mut app, files.clone()).is_empty());
    assert_eq!(*read.borrow(), files, "opened with no choice up");
}

#[test]
fn opening_files_unminimizes_and_focuses_the_window() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| bring_window_forward(ui.ctx()));
    // Nothing paints in the test: drop the font atlas upload egui expects to be applied.
    out.textures_delta.clear();
    let cmds = &out.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(cmds.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(cmds.contains(&egui::ViewportCommand::Focus));
}

/// An old file whose docking data this version can't read keeps its preferences and every one of
/// its workspaces: only the unreadable layout is dropped.
#[test]
fn unreadable_saved_docking_keeps_preferences_and_every_workspace() {
    use serde_json::json;
    let prefs = json!({"interfaceLanguage": "fr", "uiBrightness": "light"});
    for layout in [json!({"root": {"FutureNode": {}}, "floating": []}), json!(false)] {
        for hidden in [json!({"layers": {"placement": {"FuturePlacement": {}}}}), json!(["malformed"])] {
            let saved = json!({
                "engine_prefs": prefs,
                "control_bar": false,
                "docking": layout,
                "docking_hidden": hidden,
                "custom_workspaces": [{"name": "Future", "docking": layout, "dockingHidden": hidden}, {"name": "Valid", "dockTab": "Layers"}],
                "workspace_changes": [{"name": "Future", "docking": layout, "dockingHidden": hidden}],
            });
            let ui = legacy_ui(&serde_json::to_vec(&saved).unwrap()).unwrap();
            assert_eq!(ui.engine_prefs, prefs);
            assert!(!ui.control_bar);
            let names = vectorcraft_ui_egui::workspaces::names(&ui);
            for name in ["Future", "Valid"] {
                assert!(names.iter().any(|n| n == name), "{name} kept: {names:?}");
            }
        }
    }
}

/// The format boundary of the preferences file: a state with its saved fields off their defaults
/// goes through `config.toml` and comes back equal (a field TOML cannot hold fails here).
#[test]
fn a_saved_ui_state_survives_a_config_toml_round_trip() {
    use craft::settings::SettingsStore;
    use serde_json::json;
    use vectorcraft_ui_egui::{AppSettings, from_app, workspaces};
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("window.panel.float", json!({"panel":"layers"})).unwrap();
    app.run("prefs.set", json!({"key": "showToolTips", "value": false})).unwrap();
    app.ui.status_bar = false;
    app.ui.image_trace_preview = false;
    app.ui.last_folders.insert("open".to_string(), std::env::temp_dir());
    workspaces::save_as(&mut app.ui, "Mine").unwrap();
    let temp = tempfile::Builder::new().prefix("vectorcraft-config-toml-").tempdir().unwrap();
    let wanted = from_app(&app);
    let (mut store, _) = SettingsStore::<AppSettings>::open_at(temp.path());
    store.set(wanted.clone());
    store.flush().unwrap();
    let (back, report) = SettingsStore::<AppSettings>::open_at(temp.path());
    assert!(report.section_errors.is_empty(), "{:?}", report.section_errors);
    assert_eq!(back.get(), &wanted);
}

/// The file extensions the macOS bundle declares: its document types and its own exported type.
fn plist_extensions(plist: &str) -> Vec<&str> {
    ["<key>CFBundleTypeExtensions</key>", "<key>public.filename-extension</key>"]
        .iter()
        .flat_map(|key| plist.split(key).skip(1))
        .filter_map(|rest| rest.split("</array>").next())
        .flat_map(|array| array.split("<string>").skip(1))
        .filter_map(|s| s.split("</string>").next())
        .collect()
}

/// Finder offers the app for every file File › Open reads (#295, #354) but those with an
/// extension in `UNASSOCIATED_EXTS`, takes over no other app's files, and hands them to the app
/// rather than to AppKit's document machinery.
#[test]
fn the_macos_bundle_opens_every_readable_format() {
    let plist = include_str!("../../../packaging/macos/Info.plist.in");
    let declared = plist_extensions(plist);
    for e in fileio::OPEN_EXTS.iter().filter(|e| !fileio::UNASSOCIATED_EXTS.contains(e)) {
        assert!(declared.contains(e), "Info.plist.in doesn't declare .{e}");
    }
    for e in &declared {
        assert!(fileio::OPEN_EXTS.contains(e), "Info.plist.in declares .{e}, which the app doesn't open");
    }
    assert!(!plist.contains("<key>NSDocumentClass</key>"), "not an NSDocument app: AppKit would refuse the files");
    let types = plist.matches("<key>CFBundleTypeName</key>").count();
    assert!(types > 1 && plist.matches("<key>LSHandlerRank</key>").count() == types, "every document type has a rank");
    assert_eq!(plist.matches("<string>Owner</string>").count(), 2, "only VectorCraft documents and templates are owned");
}

/// The MIME types a Linux desktop gives each extension in `OPEN_EXTS` but `UNASSOCIATED_EXTS`
/// (one row per type): shared-mime-info's, or one that `ai.storyteller.vectorcraft.mime.xml`
/// declares.
const LINUX_TYPES: &[(&str, &str)] = &[
    ("vectorcraft", "application/x-vectorcraft"),
    ("drawcraft", "application/x-vectorcraft"),
    ("svg", "image/svg+xml"),
    ("svgz", "image/svg+xml-compressed"),
    ("pdf", "application/pdf"),
    ("ai", "application/illustrator"), // brand-ok: shared-mime-info's type
    ("ait", "application/x-ai-template"),
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("bmp", "image/bmp"),
    ("vctemplate", "application/x-vectorcraft-template"),
    ("dxf", "image/vnd.dxf"),
    ("emf", "image/emf"),
    ("wmf", "image/wmf"),
    ("eps", "image/x-eps"),
    ("af", "application/x-affinity"),
    ("afdesign", "application/x-affinity"),
    ("afpub", "application/x-affinity"),
    ("dwg", "image/vnd.dwg"),
    ("dws", "image/x-dwg-standards"),
    ("dwt", "image/x-dwg-template"),
    ("hpgl", "application/vnd.hp-hpgl"),
    ("plt", "application/x-hpgl-plot"),
    ("hgl", "application/x-hpgl-plot"),
    ("hpg", "application/x-hpgl-plot"),
];

/// The types in `LINUX_TYPES` that shared-mime-info defines. The MIME package declares every
/// other one.
const LINUX_SHARED_TYPES: &[&str] = &[
    "image/svg+xml",
    "image/svg+xml-compressed",
    "application/pdf",
    "application/illustrator", // brand-ok: shared-mime-info's type
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/tiff",
    "image/bmp",
    "image/vnd.dxf",
    "image/emf",
    "image/wmf",
    "image/x-eps",
    "image/vnd.dwg",
    "application/vnd.hp-hpgl",
];

/// Extensions in `LINUX_TYPES` whose type the MIME package matches by file content and not by a
/// glob, with the package's `<magic>` rule for that type (its lines joined, indentation removed).
const LINUX_BY_CONTENT: &[(&str, &str)] = &[(
    "af",
    // `MAGIC` at offset 0 and `DOCUMENT_KIND` at offset 8 (crates/affinity/src/container.rs).
    r#"<magic><match type="string" offset="0" value="\x00\xff\x4b\x41"><match type="string" offset="8" value="nsrP"/></match></magic>"#,
)];

/// The FreeBSD aarch64 package has no DWG decoder (`vectorcraft_cad::dwg::DECODES`), so its copy of
/// the desktop entry drops the MIME types of the DWG extensions.
#[test]
fn the_freebsd_aarch64_desktop_entry_does_not_list_dwg_types() {
    let package = include_str!("../../../packaging/freebsd/package.sh");
    let Some(branch) = package.split("if [[ \"$ARCH\" = aarch64 ]]; then").nth(1) else {
        panic!("package.sh has no aarch64 branch for the desktop entry")
    };
    // The branch's command without comment lines, its continuation lines joined.
    let lines: Vec<&str> =
        branch.split("\nfi").next().unwrap_or_default().lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).collect();
    let Some((last, rest)) = lines.split_last() else { panic!("the aarch64 branch is empty") };
    for l in rest {
        assert!(l.ends_with('\\'), "the aarch64 branch runs more than one command: {l}");
    }
    assert!(!last.ends_with('\\'), "the aarch64 command continues past the branch: {last}");
    let command: String = lines.iter().map(|l| l.trim_end_matches('\\')).collect::<Vec<_>>().join(" ");
    assert!(command.trim_start().starts_with("sed "), "the aarch64 branch doesn't run sed: {command}");
    assert!(command.contains(" \"$LINUX/$APP_ID.desktop\" "), "the aarch64 branch doesn't read the Linux desktop entry: {command}");
    assert!(command.contains(">\"$STAGE/share/applications/$APP_ID.desktop\""), "the aarch64 branch doesn't write the staged desktop entry");
    // Applies each `-e 's#<type>;##'` expression to the desktop entry, as sed does.
    let desktop = include_str!("../../../packaging/linux/ai.storyteller.vectorcraft.desktop");
    let staged =
        command.split("-e 's#").skip(1).filter_map(|e| e.split_once("##'")).fold(desktop.to_owned(), |text, (from, _)| text.replace(from, ""));
    let types = |text: &str| -> Vec<String> {
        text.lines().find_map(|l| l.strip_prefix("MimeType=")).unwrap_or_default().split(';').filter(|t| !t.is_empty()).map(str::to_owned).collect()
    };
    let (full, aarch64) = (types(desktop), types(&staged));
    let dwg: Vec<&str> = LINUX_TYPES.iter().filter(|(e, _)| ["dwg", "dws", "dwt"].contains(e)).map(|(_, t)| *t).collect();
    assert_eq!(dwg.len(), 3, "a MIME type for each DWG extension");
    for t in &dwg {
        assert!(full.iter().any(|f| f == t), "the desktop entry other builds install lists {t}");
    }
    let kept: Vec<String> = full.iter().filter(|t| !dwg.contains(&t.as_str())).cloned().collect();
    assert_eq!(aarch64, kept, "the aarch64 desktop entry lists every type but the DWG ones");
}

/// The desktop entry lists a MIME type for every extension in `OPEN_EXTS` but
/// `UNASSOCIATED_EXTS`, and the app's MIME package declares the types shared-mime-info doesn't
/// have.
#[test]
fn the_linux_desktop_entry_opens_every_readable_format() {
    let desktop = include_str!("../../../packaging/linux/ai.storyteller.vectorcraft.desktop");
    let mime = include_str!("../../../packaging/linux/ai.storyteller.vectorcraft.mime.xml");
    let listed: Vec<&str> =
        desktop.lines().find_map(|l| l.strip_prefix("MimeType=")).unwrap_or_default().split(';').filter(|t| !t.is_empty()).collect();
    // Each type the MIME package declares, with the extensions of its globs and its `<magic>`
    // rule (empty when it has none) in the form `LINUX_BY_CONTENT` gives.
    let declared: Vec<(&str, Vec<&str>, String)> = mime
        .split("<mime-type type=\"")
        .skip(1)
        .map(|block| {
            let body = block.split("</mime-type>").next().unwrap_or_default();
            let globs = body.split("<glob pattern=\"*.").skip(1).filter_map(|g| g.split('"').next()).collect();
            let magic = match (body.find("<magic"), body.find("</magic>")) {
                (Some(start), Some(end)) => body[start..end + "</magic>".len()].lines().map(str::trim).collect(),
                _ => String::new(),
            };
            (block.split('"').next().unwrap_or_default(), globs, magic)
        })
        .collect();
    let mut associated: Vec<&str> = fileio::OPEN_EXTS.iter().copied().filter(|e| !fileio::UNASSOCIATED_EXTS.contains(e)).collect();
    let mut typed: Vec<&str> = LINUX_TYPES.iter().map(|(e, _)| *e).collect();
    associated.sort_unstable();
    typed.sort_unstable();
    typed.dedup();
    assert_eq!(typed, associated, "a MIME type for each extension the packaging associates with the app");
    for (e, t) in LINUX_TYPES {
        assert!(listed.contains(t), "the desktop entry doesn't list {t} (.{e})");
        let package = declared.iter().find(|(name, ..)| name == t);
        if LINUX_SHARED_TYPES.contains(t) {
            assert!(package.is_none(), "{t} is shared-mime-info's, and the MIME package declares it again");
            continue;
        }
        let Some((_, globs, magic)) = package else { panic!("the MIME package doesn't declare {t} (.{e})") };
        if let Some((_, rule)) = LINUX_BY_CONTENT.iter().find(|(content, _)| content == e) {
            assert!(!globs.contains(e), "{t} matches .{e} files by content only");
            assert_eq!(magic, rule, "{t}'s magic rule for .{e} files");
        } else {
            assert!(globs.contains(e), "{t} has no *.{e} glob");
        }
    }
    for t in &listed {
        assert!(LINUX_TYPES.iter().any(|(_, known)| known == t), "the desktop entry lists {t}, which the app doesn't open");
    }
    for (t, globs, _) in &declared {
        assert!(listed.contains(t), "the desktop entry doesn't list the declared {t}");
        for g in globs {
            assert!(LINUX_TYPES.contains(&(*g, *t)), "{t}'s *.{g} isn't a file the app opens as {t}");
        }
    }
}
