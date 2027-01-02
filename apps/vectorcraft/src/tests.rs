use super::*;

/// A start that automation can use lists no installed color profiles: with a control channel, or when the saved settings
/// let agents in.
#[test]
fn a_start_that_automation_can_use_lists_no_installed_profiles() {
    use craft::automation::agents::{AgentSettings, AgentSwitch};
    use vectorcraft_ui_egui::agents::Agents;
    let agents = |flag, launcher, connect, allow_agent_control| {
        let mut settings = AgentSettings::default();
        settings.allow_agent_control = allow_agent_control;
        let switch = AgentSwitch::fixed(flag, launcher);
        Agents::new(None, "VectorCraft test".into(), switch, settings, Box::new(|_, _| Ok(()))).with_connect_agents(connect)
    };
    for (controlled, agents, listed) in [
        (false, None, true),
        (true, None, false),
        (false, Some(agents(false, false, true, true)), false),
        (false, Some(agents(true, true, false, true)), false),
        (false, Some(agents(false, false, true, false)), true),
        (false, Some(agents(false, false, false, true)), true),
    ] {
        assert_eq!(
            lists_installed_profiles(controlled, agents.as_ref()),
            listed,
            "controlled: {controlled}, allowed: {:?}",
            agents.as_ref().map(Agents::allowed)
        );
    }
}

/// Control requests of an app started without folders lose every file when the saved setting is turned off, and those of
/// an app started with folders keep them whatever it says.
#[test]
fn control_without_folders_ends_with_the_saved_setting() {
    use vectorcraft_ui_egui::agents::Agents;
    let dir = tempfile::tempdir().unwrap();
    agent_settings::write_files_outside_folders(dir.path(), true).unwrap();
    let switch = craft::automation::agents::AgentSwitch::fixed(true, true);
    let agents = Agents::new(None, "VectorCraft test".into(), switch, Default::default(), Box::new(|_, _| Ok(())));
    let folder = dir.path().to_path_buf();
    let agents = agents.with_files_outside_folders(true, Box::new(Ok), Box::new(|| None), move || agent_settings::files_outside_folders(&folder));
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), vectorcraft_ui_egui::Services::default());
    app.set_agents(agents.launched_with_control(Some(1)));

    let any = control_roots(&app, &SessionFiles::Any);
    let own = SessionFiles::new(&[dir.path()], &[dir.path()], || true, str::to_owned).unwrap();
    assert!(any.grants_any_file() && !control_roots(&app, &own).is_any_file());
    agent_settings::write_files_outside_folders(dir.path(), false).unwrap();
    assert!(any.is_any_file() && !any.grants_any_file());
}

#[test]
fn windows_clipboard_shortcuts_read_text_only_for_an_editor() {
    use egui::{Event, Key, Modifiers};

    assert!(!native_options(false, true).clipboard_shortcuts);
    assert!(native_options(false, false).clipboard_shortcuts);
    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let press = |key, modifiers| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
    let mut canvas = vec![press(Key::V, ctrl), press(Key::Insert, Modifiers::SHIFT)];
    host_services::windows_clipboard_keys(&mut canvas, false, || panic!("canvas paste must leave the read to the worker"));
    assert_eq!(canvas.len(), 3);
    assert!(matches!(&canvas[0], Event::Key { key: Key::V, pressed: true, modifiers, .. } if *modifiers == ctrl));
    assert!(matches!(&canvas[1], Event::Key { key: Key::V, pressed: true, modifiers, .. } if *modifiers == ctrl));
    assert!(matches!(&canvas[2], Event::Key { key: Key::V, pressed: false, .. }));

    let mut editor = vec![press(Key::C, ctrl), press(Key::X, ctrl), press(Key::V, ctrl), press(Key::Insert, Modifiers::SHIFT)];
    host_services::windows_clipboard_keys(&mut editor, true, || Some("clipboard text".into()));
    let [Event::Copy, Event::Cut, Event::Paste(first), Event::Paste(second)] = editor.as_slice() else {
        panic!("the editor must receive Copy, Cut, and both pastes");
    };
    assert_eq!(first, "clipboard text");
    assert_eq!(second, first);
}

#[test]
fn windows_paste_in_the_same_batch_as_a_click_uses_the_new_focus() {
    use egui::{Event, Key, Modifiers};

    for (started_in_editor, clicked_editor) in [(false, true), (true, false)] {
        let ctx = egui::Context::default();
        let editor = egui::Id::unique("editor");
        let mut editor_text = String::new();
        let mut route = host_services::WindowsClipboardKeys::default();
        let mut reads = 0;
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        let click =
            Event::PointerButton { pos: egui::pos2(10.0, 10.0), button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
        let paste = Event::Key { key: Key::V, physical_key: Some(Key::V), pressed: true, repeat: false, modifiers: ctrl };
        if started_in_editor {
            ctx.memory_mut(|memory| memory.request_focus(editor));
        }
        let typing = |_: &egui::RawInput| ctx.memory(|memory| memory.has_focus(editor));
        let mut raw = egui::RawInput { events: vec![click.clone(), paste], ..Default::default() };
        let _ = route.route(
            &ctx,
            &mut raw,
            typing,
            || None,
            |_| {
                reads += 1;
                Ok(Some("clipboard text".into()))
            },
        );
        assert_eq!(raw.events, [click]);
        assert_eq!(reads, 0);

        ctx.run_ui(raw, |ui| {
            egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
            ui.ctx().memory_mut(|memory| {
                if clicked_editor {
                    memory.request_focus(editor);
                } else {
                    memory.surrender_focus(editor);
                }
            });
        })
        .drop_without_applying_deltas();

        let mut raw = egui::RawInput::default();
        let _ = route.route(
            &ctx,
            &mut raw,
            typing,
            || None,
            |_| {
                reads += 1;
                Ok(Some("clipboard text".into()))
            },
        );
        if clicked_editor {
            assert!(matches!(raw.events.as_slice(), [Event::Paste(text)] if text == "clipboard text"));
            assert_eq!(reads, 1);
        } else {
            assert!(matches!(raw.events.as_slice(), [Event::Key { key: Key::V, pressed: true, .. }]));
            assert_eq!(reads, 0);
        }
        ctx.run_ui(raw, |ui| {
            egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
        })
        .drop_without_applying_deltas();
        assert_eq!(editor_text, if clicked_editor { "clipboard text" } else { "" });
    }
}

#[test]
fn windows_editor_paste_reads_text_published_by_a_preceding_copy_or_cut() {
    use std::sync::Arc;

    use egui::text::{CCursor, CCursorRange};
    use egui::{Event, Key, Modifiers, OutputCommand};

    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let press = |key| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers: ctrl };
    let stamp = |sequence| Arc::new(clipboard::ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1]) });
    for (key, write, separate_batches) in
        [(Key::C, Event::Copy, false), (Key::X, Event::Cut, false), (Key::C, Event::Copy, true), (Key::X, Event::Cut, true)]
    {
        let ctx = egui::Context::default();
        let editor = egui::Id::unique("copy and paste editor");
        host_services::install_clipboard_focus(&ctx);
        let mut editor_text = String::from("selected text");
        let end = editor_text.len();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.ctx().memory_mut(|memory| memory.request_focus(editor));
            let mut output = egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
            output.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(end))));
            output.state.store(ui.ctx(), editor);
        })
        .drop_without_applying_deltas();
        let typing = |_: &egui::RawInput| ctx.memory(|memory| memory.has_focus(editor));

        let mut route = host_services::WindowsClipboardKeys::default();
        let mut raw = egui::RawInput { events: vec![press(key)], ..Default::default() };
        if !separate_batches {
            raw.events.push(press(Key::V));
        }
        let _ = route.route(&ctx, &mut raw, typing, || Some(stamp(10)), |_| panic!("the write must run in the first frame"));
        assert_eq!(raw.events, [write]);
        let output = ctx.run_ui(raw, |ui| {
            egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
        });
        let Some(published_text) = output.platform_output.commands.iter().find_map(|command| match command {
            OutputCommand::CopyText(text) => Some(text),
            _ => None,
        }) else {
            panic!("the editor must publish its selected text");
        };
        assert_eq!(published_text, "selected text");

        let published = stamp(11);
        route.publication_finished(egui::ViewportId::ROOT, Some(clipboard::ClipboardStamp { sequence: 11, owner: Some(1), formats: Some(vec![1]) }));
        let mut raw = egui::RawInput { events: if separate_batches { vec![press(Key::V)] } else { vec![] }, ..Default::default() };
        let _ = route.route(
            &ctx,
            &mut raw,
            typing,
            || Some(published.clone()),
            |offer| {
                if offer.is_some_and(|offer| clipboard::same_offer(offer, &published, None)) {
                    Ok(Some(published_text.clone()))
                } else {
                    Err(craft::platform::clipboard::ClipboardError::Other("the system clipboard changed".into()))
                }
            },
        );
        assert!(matches!(raw.events.as_slice(), [Event::Paste(text)] if text == published_text));
        output.drop_without_applying_deltas();
    }
}

/// Ctrl+X and then Ctrl+V or Ctrl+Alt+V (Paste without Formatting) in one batch with a drawing tool's value box open: the
/// paste reads the text the Cut published, also when a click earlier in the batch opens the box. With no box open, the
/// paste keeps the clipboard its key saw.
#[test]
fn windows_value_box_paste_reads_text_published_by_a_preceding_cut() {
    use std::sync::Arc;

    use egui::{Event, Key, Modifiers, ViewportId};

    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let press = |key, modifiers| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
    let stamp = |sequence| clipboard::ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1]) };
    let plain = Modifiers { alt: true, ..ctrl };
    let click = Event::PointerButton { pos: egui::pos2(10.0, 10.0), button: egui::PointerButton::Primary, pressed: true, modifiers: ctrl };
    let cases = [(true, ctrl, 11), (true, plain, 11), (false, ctrl, 10), (false, plain, 10)];
    for (value_box, modifiers, sequence, clicked) in cases.into_iter().flat_map(|(b, m, s)| [(b, m, s, false), (b, m, s, true)]) {
        let ctx = egui::Context::default();
        let show = |open: bool| ctx.data_mut(|data| data.insert_temp(egui::Id::unique("vectorcraft.value-box.has-keys"), open));
        show(value_box && !clicked);
        let mut route = host_services::WindowsClipboardKeys::default();
        let mut raw = egui::RawInput { events: vec![press(Key::X, ctrl), press(Key::V, modifiers)], ..Default::default() };
        if clicked {
            raw.events.insert(0, click.clone());
        }
        route.route(&ctx, &mut raw, |_| false, || Some(Arc::new(stamp(10))), |_| panic!("canvas must not read text"));
        if clicked {
            assert_eq!(raw.events, std::slice::from_ref(&click));
            ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
            show(value_box);
            raw = egui::RawInput::default();
            route.route(&ctx, &mut raw, |_| false, || panic!("the presses were seen"), |_| panic!("canvas must not read text"));
        }
        assert_eq!(raw.events, [Event::Cut]);
        ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
        route.publication_finished(ViewportId::ROOT, Some(stamp(11)));

        let mut raw = egui::RawInput::default();
        let offer = route.route(&ctx, &mut raw, |_| false, || panic!("the press was seen"), |_| panic!("canvas must not read text"));
        assert_eq!(offer.map(|offer| offer.sequence), Some(sequence), "value box open: {value_box}, {modifiers:?}, clicked: {clicked}");
        assert_eq!(raw.events, [press(Key::V, modifiers)]);
    }
}

#[test]
fn windows_paste_replayed_after_a_runtime_click_uses_canvas_focus() {
    use craft::behavior::{Input, Sense};
    use craft::ui::runtime::focus::{self, FocusTarget, KeyUse};
    use craft::ui::testing::Frames;
    use craft::ui::testing::focus::{Stop, press_shape, primary_button, register_stop, widget};
    use egui::{Event, Key, Modifiers};

    let ctx = Frames::new().ctx;
    host_services::install_clipboard_focus(&ctx);
    let editor = egui::Id::unique("clipboard runtime editor");
    let canvas = egui::Id::unique("clipboard runtime canvas");
    let show = |ui: &mut egui::Ui| {
        widget(ui, editor);
        register_stop(ui.ctx(), Stop::new(editor, KeyUse::of(Input::Text)).text());
        let rect = widget(ui, canvas);
        register_stop(ui.ctx(), Stop::new(canvas, KeyUse::CANVAS));
        press_shape(ui, rect, Sense::CLICK | Sense::TAKE_FOCUS, canvas);
        rect
    };
    let mut canvas_rect = egui::Rect::NOTHING;
    ctx.run_ui(egui::RawInput::default(), |ui| {
        canvas_rect = show(ui);
        assert!(focus::request(ui.ctx(), FocusTarget::Id(editor)));
    })
    .drop_without_applying_deltas();

    let mut route = host_services::WindowsClipboardKeys::default();
    let typing = |raw: &egui::RawInput| host_services::clipboard_input_typing(&ctx, raw);
    let click = primary_button(canvas_rect.center(), true);
    let paste = Event::Key {
        key: Key::V,
        physical_key: Some(Key::V),
        pressed: true,
        repeat: false,
        modifiers: Modifiers { ctrl: true, command: true, ..Modifiers::NONE },
    };
    let mut raw = egui::RawInput { events: vec![click.clone(), paste.clone()], ..Default::default() };
    assert!(typing(&raw));
    let no_text = |_: Option<&clipboard::ClipboardStamp>| panic!("the canvas paste must leave the data read to the worker");
    let _ = route.route(&ctx, &mut raw, typing, || None, no_text);
    assert_eq!(raw.events, [click]);
    ctx.run_ui(raw, |ui| {
        show(ui);
        assert!(focus::has(ui.ctx(), editor));
    })
    .drop_without_applying_deltas();
    assert!(focus::has(&ctx, canvas));

    let mut raw = egui::RawInput::default();
    let _ = route.route(&ctx, &mut raw, typing, || None, no_text);
    assert_eq!(raw.events, std::slice::from_ref(&paste));
}

#[test]
fn windows_paste_uses_the_text_focus_of_the_receiving_viewport() {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let panel = egui::ViewportId::from_hash_of("clipboard test panel");
    let root = egui::ViewportId::ROOT;
    let editor = egui::Id::unique("clipboard test panel editor");
    let mut text = String::new();
    let mut raw = egui::RawInput { viewport_id: panel, ..Default::default() };
    let panel_info = raw.viewports.entry(panel).or_default();
    panel_info.parent = Some(root);
    panel_info.focused = Some(true);
    raw.viewports.entry(root).or_default().focused = Some(false);
    host_services::install_clipboard_focus(&ctx);
    ctx.run_ui(raw.clone(), |ui| {
        ui.ctx().memory_mut(|memory| memory.request_focus(editor));
        egui::TextEdit::singleline(&mut text).id(editor).show(ui);
    })
    .drop_without_applying_deltas();

    let mut previous = egui::RawInput::default();
    previous.viewports.entry(panel).or_default().focused = Some(false);
    previous.viewports.entry(root).or_default().focused = Some(true);
    ctx.run_ui(previous, |ui| {
        ui.ctx().show_viewport_deferred(panel, egui::ViewportBuilder::default(), |_, _| {});
    })
    .drop_without_applying_deltas();
    assert_eq!(craft::ui::runtime::windows::WindowHost::of(&ctx).key_window(), root);

    raw.events.push(egui::Event::Key {
        key: egui::Key::V,
        physical_key: Some(egui::Key::V),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE },
    });
    let _ = host_services::WindowsClipboardKeys::default().route(
        &ctx,
        &mut raw,
        |raw| host_services::clipboard_input_typing(&ctx, raw),
        || None,
        |_| Ok(Some("panel clipboard text".into())),
    );
    assert!(matches!(raw.events.as_slice(), [egui::Event::Paste(text)] if text == "panel clipboard text"));
    ctx.run_ui(raw, |ui| {
        egui::TextEdit::singleline(&mut text).id(editor).show(ui);
    })
    .drop_without_applying_deltas();
    assert_eq!(text, "panel clipboard text");
}

#[test]
fn windows_standalone_canvas_paste_captures_its_offer() {
    let ctx = egui::Context::default();
    let original = Arc::new(clipboard::ClipboardStamp { sequence: 10, owner: Some(1), formats: Some(vec![1]) });
    let mut raw = egui::RawInput {
        events: vec![egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() },
        }],
        ..Default::default()
    };
    let offer = host_services::WindowsClipboardKeys::default()
        .route(&ctx, &mut raw, |_| false, || Some(original.clone()), |_| panic!("canvas must not read text"))
        .expect("a standalone paste must capture its offer");
    assert!(clipboard::same_offer(&offer, &original, None));
    let replacement = Arc::new(clipboard::ClipboardStamp { sequence: 11, owner: Some(1), formats: Some(vec![1]) });
    assert!(!clipboard::same_offer(&offer, &replacement, None));

    let mut route = host_services::WindowsClipboardKeys::default();
    let mut raw = egui::RawInput {
        events: vec![egui::Event::Key { key: egui::Key::Paste, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }],
        ..Default::default()
    };
    let token = route.capture_native(raw.viewport_id, clipboard::ClipboardStamp { sequence: 10, owner: Some(1), formats: None });
    route.receive_native(&raw, &[eframe::NativeKeyToken { event_index: 0, token }]);
    let offer = route
        .route(&ctx, &mut raw, |_| false, || Some(Arc::clone(&replacement)), |_| panic!("canvas must not read text"))
        .expect("the native Paste key must use its receipt");
    assert!(clipboard::same_offer(&offer, &original, None));
}

#[test]
fn windows_editor_busy_paste_reports_the_error_without_inserting() {
    let ctx = egui::Context::default();
    let mut raw = egui::RawInput {
        events: vec![egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers { ctrl: true, command: true, ..Default::default() },
        }],
        ..Default::default()
    };
    let mut asked = false;
    host_services::WindowsClipboardKeys::default().route(
        &ctx,
        &mut raw,
        |_| true,
        || None,
        |offer| {
            assert!(offer.is_none());
            asked = true;
            Err(craft::platform::clipboard::ClipboardError::Busy)
        },
    );
    assert!(asked, "the paste asked for the clipboard's text");
    let reported = ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::unique("vectorcraft.clipboard.key_error")));
    assert_eq!(reported.as_deref(), Some("another app is using the clipboard. Try pasting again."));
    assert!(raw.events.is_empty());
}

#[test]
fn windows_editor_copy_dependencies_survive_input_batches() {
    check_windows_editor_copy_dependencies(true, true);
}

#[test]
fn windows_editor_noop_copy_rejects_a_later_external_offer() {
    check_windows_editor_copy_dependencies(false, false);
}

#[test]
fn windows_editor_failed_copy_rejects_a_later_external_offer() {
    check_windows_editor_copy_dependencies(true, false);
}

fn check_windows_editor_copy_dependencies(outputs: bool, publishes: bool) {
    use egui::{Event, Key, Modifiers};

    let ctrl = Modifiers { ctrl: true, command: true, ..Default::default() };
    let press = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: ctrl };
    let stamp = |sequence| Arc::new(clipboard::ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1]) });
    for separate_batches in [false, true] {
        for delayed_copy in [false, true] {
            if separate_batches && !delayed_copy && !publishes {
                continue;
            }
            let ctx = egui::Context::default();
            host_services::install_clipboard_focus(&ctx);
            let mut route = host_services::WindowsClipboardKeys::default();
            let mut raw = egui::RawInput::default();
            if delayed_copy {
                raw.events.push(Event::PointerButton {
                    pos: egui::pos2(10.0, 10.0),
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                });
            }
            raw.events.push(press(Key::C));
            if !separate_batches {
                raw.events.push(press(Key::V));
            }
            let mut early_reads = 0;
            route.route(
                &ctx,
                &mut raw,
                |_| true,
                || Some(stamp(10)),
                |_| {
                    early_reads += 1;
                    Ok(None)
                },
            );
            assert_eq!(early_reads, 0, "navigation precedes paste");
            if delayed_copy {
                ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();
                raw = egui::RawInput { events: if separate_batches { vec![press(Key::V)] } else { vec![] }, ..Default::default() };
                route.route(
                    &ctx,
                    &mut raw,
                    |_| true,
                    || Some(stamp(10)),
                    |_| {
                        early_reads += 1;
                        Ok(None)
                    },
                );
                assert_eq!(early_reads, 0, "copy needs its own pass");
            }
            assert_eq!(raw.events, [Event::Copy]);
            let output = ctx.run_ui(raw, |ui| {
                if outputs {
                    ui.ctx().copy_text("selected text".into());
                }
            });
            if outputs {
                assert!(
                    output
                        .platform_output
                        .commands
                        .iter()
                        .any(|command| { matches!(command, egui::OutputCommand::CopyText(text) if text == "selected text") })
                );
                route.publication_finished(
                    egui::ViewportId::ROOT,
                    publishes.then(|| clipboard::ClipboardStamp { sequence: 11, owner: Some(1), formats: Some(vec![1]) }),
                );
            }
            output.drop_without_applying_deltas();
            let mut raw =
                egui::RawInput { events: if separate_batches && !delayed_copy { vec![press(Key::V)] } else { vec![] }, ..Default::default() };
            route.route(
                &ctx,
                &mut raw,
                |_| true,
                || Some(stamp(11)),
                |offer| {
                    assert_eq!(offer.map(|offer| offer.sequence), Some(if publishes { 11 } else { 10 }));
                    if publishes {
                        Ok(Some("selected text".into()))
                    } else {
                        Err(craft::platform::clipboard::ClipboardError::Other("clipboard changed".into()))
                    }
                },
            );
            if publishes {
                assert!(matches!(raw.events.as_slice(), [Event::Paste(text)] if text == "selected text"));
            } else {
                assert!(raw.events.is_empty());
            }
        }
    }
}

#[test]
fn windows_editor_deferred_paste_rejects_replaced_copy_publication() {
    use egui::text::{CCursor, CCursorRange};
    use egui::{Event, Key, Modifiers, OutputCommand};

    let ctx = egui::Context::default();
    host_services::install_clipboard_focus(&ctx);
    let editor = egui::Id::unique("clipboard publication editor");
    let selected_text = "editor copy C";
    let mut editor_text = selected_text.to_owned();
    ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.ctx().memory_mut(|memory| memory.request_focus(editor));
        let mut output = egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
        output.state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(selected_text.len()))));
        output.state.store(ui.ctx(), editor);
    })
    .drop_without_applying_deltas();
    let typing = |_: &egui::RawInput| ctx.memory(|memory| memory.has_focus(editor));

    let stamp = |sequence, owner| Arc::new(clipboard::ClipboardStamp { sequence, owner: Some(owner), formats: Some(vec![13]) });
    let mut current_offer = (stamp(10, 1), "original offer A");
    let mut route = host_services::WindowsClipboardKeys::default();
    let mut raw = egui::RawInput {
        events: vec![
            Event::Copy,
            Event::Key {
                key: Key::V,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers { ctrl: true, command: true, ..Modifiers::NONE },
            },
        ],
        ..Default::default()
    };
    assert!(typing(&raw));
    let token = route.capture_native(
        egui::ViewportId::ROOT,
        clipboard::ClipboardStamp { sequence: current_offer.0.sequence, owner: current_offer.0.owner, formats: None },
    );
    route.receive_native(&raw, &[eframe::NativeKeyToken { event_index: 1, token }]);
    route.route(&ctx, &mut raw, typing, || panic!("the press already has a receipt"), |_| panic!("the paste must defer until after the copy"));
    assert_eq!(raw.events, [Event::Copy]);
    let output = ctx.run_ui(raw, |ui| {
        egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
    });
    let copied_text = output
        .platform_output
        .commands
        .iter()
        .find_map(|command| match command {
            OutputCommand::CopyText(text) => Some(text.as_str()),
            _ => None,
        })
        .expect("the editor must publish the selection");
    current_offer = (stamp(11, 2), copied_text);
    let published = std::mem::replace(&mut current_offer, (stamp(12, 3), "replacement offer B"));
    assert_eq!(published.1, selected_text);
    route.publication_finished(
        egui::ViewportId::ROOT,
        Some(clipboard::ClipboardStamp { sequence: published.0.sequence, owner: published.0.owner, formats: published.0.formats.clone() }),
    );

    let mut raw = egui::RawInput::default();
    assert!(typing(&raw));
    let mut checked_publication = false;
    route.route(
        &ctx,
        &mut raw,
        typing,
        || panic!("deferred replay must use the publication receipt"),
        |offer| {
            assert!(offer.is_some_and(|offer| clipboard::same_offer(offer, &published.0, None)));
            checked_publication = true;
            if offer.is_some_and(|offer| clipboard::same_offer(offer, &current_offer.0, None)) {
                Ok(Some(current_offer.1.to_owned()))
            } else {
                Err(craft::platform::clipboard::ClipboardError::Other("the system clipboard changed".into()))
            }
        },
    );
    assert!(checked_publication);
    output.drop_without_applying_deltas();
    ctx.run_ui(raw, |ui| {
        egui::TextEdit::singleline(&mut editor_text).id(editor).show(ui);
    })
    .drop_without_applying_deltas();
    assert_eq!(editor_text, selected_text, "the paste must insert no text after the copy publication was replaced");
}

#[test]
fn windows_identical_paste_presses_keep_separate_native_offers() {
    use egui::{Event, Key, Modifiers, ViewportId};

    let ctx = egui::Context::default();
    let mut route = host_services::WindowsClipboardKeys::default();
    let press = Event::Key {
        key: Key::V,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers { ctrl: true, command: true, ..Modifiers::NONE },
    };
    let stamp = |sequence| clipboard::ClipboardStamp { sequence, owner: Some(1), formats: None };
    let first = route.capture_native(ViewportId::ROOT, stamp(10));
    let second = route.capture_native(ViewportId::ROOT, stamp(11));
    let mut raw = egui::RawInput { events: vec![press.clone(), Event::Text("between".into()), press.clone()], ..Default::default() };
    route.receive_native(&raw, &[eframe::NativeKeyToken { event_index: 0, token: first }, eframe::NativeKeyToken { event_index: 2, token: second }]);
    let later = Arc::new(stamp(12));
    let first_offer = route.route(&ctx, &mut raw, |_| false, || Some(Arc::clone(&later)), |_| panic!("canvas must not read text"));
    assert_eq!(first_offer.as_ref().map(|offer| offer.sequence), Some(10));
    assert_eq!(raw.events.as_slice(), std::slice::from_ref(&press));
    ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

    // The intervening edit gets its own pass without losing the next native receipt.
    let mut raw = egui::RawInput::default();
    let edit_offer =
        route.route(&ctx, &mut raw, |_| false, || panic!("the queued press already has a receipt"), |_| panic!("canvas must not read text"));
    assert!(edit_offer.is_none());
    assert_eq!(raw.events, [Event::Text("between".into())]);
    ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

    let mut raw = egui::RawInput::default();
    let second_offer =
        route.route(&ctx, &mut raw, |_| false, || panic!("the second press already has a receipt"), |_| panic!("canvas must not read text"));
    assert_eq!(second_offer.as_ref().map(|offer| offer.sequence), Some(11));
    assert_eq!(raw.events, [press]);
}

#[test]
fn windows_clipboard_receipts_stay_in_their_viewport_and_expire_on_close() {
    use egui::{Event, Key, Modifiers, ViewportId};

    let ctx = egui::Context::default();
    let mut route = host_services::WindowsClipboardKeys::default();
    let root = ViewportId::ROOT;
    let panel = ViewportId::from_hash_of("clipboard panel");
    let paste = Event::Key { key: Key::Insert, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::SHIFT };
    let stamp = |sequence| clipboard::ClipboardStamp { sequence, owner: Some(1), formats: None };
    let input = |viewport_id, events| {
        let mut raw = egui::RawInput { viewport_id, events, ..Default::default() };
        raw.viewports.entry(panel).or_default();
        raw
    };
    ctx.run_ui(input(panel, Vec::new()), |_| {}).drop_without_applying_deltas();
    let root_token = route.capture_native(root, stamp(10));
    let panel_token = route.capture_native(panel, stamp(0));
    let mut panel_raw = input(panel, vec![Event::Copy, paste.clone()]);
    let mut root_raw = input(root, vec![paste.clone()]);
    route.receive_native(&panel_raw, &[eframe::NativeKeyToken { event_index: 1, token: panel_token }]);
    route.receive_native(&root_raw, &[eframe::NativeKeyToken { event_index: 0, token: root_token }]);
    let no_capture = || panic!("the press already has a receipt");
    assert!(route.route(&ctx, &mut panel_raw, |_| true, no_capture, |_| panic!("panel paste must defer")).is_none());
    assert_eq!(panel_raw.events, [Event::Copy]);
    route.publication_finished(root, Some(stamp(12)));
    let root_offer = route.route(&ctx, &mut root_raw, |_| false, no_capture, |_| panic!("canvas must not read text"));
    assert_eq!(root_offer.as_ref().map(|offer| offer.sequence), Some(10));
    ctx.run_ui(panel_raw, |_| {}).drop_without_applying_deltas();

    let mut panel_raw = input(panel, Vec::new());
    let mut read = false;
    route.route(
        &ctx,
        &mut panel_raw,
        |_| true,
        no_capture,
        |offer| {
            read = true;
            let offer = offer.expect("an unavailable sequence still has a native receipt");
            assert_eq!(offer.sequence, 0);
            assert!(!clipboard::same_offer(offer, &stamp(12), None));
            Ok(None)
        },
    );
    assert!(read);

    let token = route.capture_native(panel, stamp(13));
    let mut panel_raw = input(panel, vec![Event::Copy, paste.clone()]);
    route.receive_native(&panel_raw, &[eframe::NativeKeyToken { event_index: 1, token }]);
    route.route(&ctx, &mut panel_raw, |_| true, no_capture, |_| panic!("panel paste must defer"));
    route.publication_finished(panel, Some(stamp(14)));
    let retired = route.capture_native(panel, stamp(15));
    route.window_destroyed(panel);
    let mut reopened = input(panel, vec![paste]);
    route.receive_native(&reopened, &[eframe::NativeKeyToken { event_index: 0, token: retired }]);
    let offer = route.route(&ctx, &mut reopened, |_| false, || Some(Arc::new(stamp(16))), |_| panic!("canvas must not read text"));
    assert_eq!(offer.as_ref().map(|offer| offer.sequence), Some(16));
    assert!(matches!(reopened.events.as_slice(), [Event::Key { key: Key::V, pressed: true, .. }, Event::Key { key: Key::V, pressed: false, .. }]));
}

#[test]
fn windows_deferred_canvas_paste_keeps_the_offer_from_the_shortcut() {
    use std::sync::Arc;

    let ctx = egui::Context::default();
    let mut route = host_services::WindowsClipboardKeys::default();
    let stamp = |sequence| Arc::new(clipboard::ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1, 2]) });
    let click = egui::Event::PointerButton {
        pos: egui::pos2(10.0, 10.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    let paste = egui::Event::Key {
        key: egui::Key::V,
        physical_key: Some(egui::Key::V),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE },
    };
    let original = stamp(10);
    let mut raw = egui::RawInput { events: vec![click.clone(), paste.clone()], ..Default::default() };
    let no_text = |_: Option<&clipboard::ClipboardStamp>| panic!("the canvas must leave the data read to the worker");
    assert!(route.route(&ctx, &mut raw, |_| false, || Some(original.clone()), no_text).is_none());
    assert_eq!(raw.events, [click]);
    ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

    let replacement = stamp(11);
    let mut raw = egui::RawInput { events: vec![paste.clone()], ..Default::default() };
    let replayed = route
        .route(&ctx, &mut raw, |_| false, || Some(replacement.clone()), no_text)
        .unwrap_or_else(|| panic!("the replayed key must carry an offer"));
    assert_eq!(raw.events, std::slice::from_ref(&paste));
    assert!(clipboard::same_offer(&replayed, &original, None));
    assert!(!clipboard::same_offer(&replayed, &replacement, None));
    ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

    let mut raw = egui::RawInput::default();
    let next = route
        .route(&ctx, &mut raw, |_| false, || panic!("the queued key already has an offer"), no_text)
        .unwrap_or_else(|| panic!("the later key must carry its own offer"));
    assert_eq!(raw.events, [paste]);
    assert!(clipboard::same_offer(&next, &replacement, None));
}

#[test]
fn windows_deferred_canvas_paste_bindings_keep_the_original_offer() {
    use std::sync::Arc;

    use craft::keymap::{CommandDef, CommandRef, Overrides, Scope};
    use craft::ui::runtime::commands::{self, AppCatalog, CommandInput};
    use craft::ui::testing::Frames;
    use egui::{Event, Key, Modifiers};

    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let stamp = |sequence| Arc::new(clipboard::ClipboardStamp { sequence, owner: Some(1), formats: Some(vec![1, 2]) });
    let click = Event::PointerButton { pos: egui::pos2(10.0, 10.0), button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
    let check = |ctx: &egui::Context, key, modifiers| {
        let mut route = host_services::WindowsClipboardKeys::default();
        let paste = Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
        let mut raw = egui::RawInput { events: vec![click.clone(), paste.clone()], ..Default::default() };
        let no_text = |_: Option<&clipboard::ClipboardStamp>| panic!("the canvas binding must stay a key event");
        let original = stamp(10);
        let viewport = raw.viewport_id;
        let token = route.capture_native(viewport, clipboard::ClipboardStamp { sequence: 10, owner: Some(1), formats: None });
        route.receive_native(&raw, &[eframe::NativeKeyToken { event_index: 1, token }]);
        assert!(route.route(ctx, &mut raw, |_| false, || panic!("the binding already has a native receipt"), no_text).is_none());
        assert_eq!(raw.events, std::slice::from_ref(&click));
        ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

        let mut raw = egui::RawInput::default();
        let replacement = stamp(11);
        let replayed = route
            .route(ctx, &mut raw, |_| false, || Some(replacement.clone()), no_text)
            .unwrap_or_else(|| panic!("the replayed {key:?} binding must carry an offer"));
        assert_eq!(raw.events, std::slice::from_ref(&paste));
        assert!(clipboard::same_offer(&replayed, &original, None));
        assert!(!clipboard::same_offer(&replayed, &replacement, None));

        let mut standalone = egui::RawInput { events: vec![paste.clone()], ..Default::default() };
        let captured = host_services::WindowsClipboardKeys::default()
            .route(ctx, &mut standalone, |_| false, || Some(original.clone()), no_text)
            .expect("a standalone canvas binding must capture its offer");
        assert!(clipboard::same_offer(&captured, &original, None));
        assert!(!clipboard::same_offer(&captured, &replacement, None));

        let mut editor_events = vec![paste];
        host_services::windows_clipboard_keys(&mut editor_events, true, || panic!("the canvas binding is not a text paste chord"));
        assert!(matches!(editor_events.as_slice(), [Event::Key { key: replayed, .. }] if *replayed == key));
    };

    for (key, modifiers) in [
        (Key::V, Modifiers { shift: true, ..ctrl }),
        (Key::F, ctrl),
        (Key::B, ctrl),
        (Key::V, Modifiers { alt: true, shift: true, ..ctrl }),
        (Key::V, Modifiers { alt: true, ..ctrl }),
        (Key::F4, Modifiers::NONE),
    ] {
        check(&egui::Context::default(), key, modifiers);
    }

    let id = "edit.pasteInPlace";
    let catalog =
        AppCatalog::new(vec![CommandDef::new(CommandRef::new(id), "Paste in Place", Scope::app())], 1).unwrap_or_else(|error| panic!("{error:?}"));
    let mut overrides = Overrides::default();
    assert!(overrides.insert(id, vec!["Cmd+Shift+P".into()]));
    let mut frames = Frames::new();
    frames.commands(CommandInput::new().catalog(catalog).overrides(Arc::new(overrides)));
    frames.frame(Vec::new(), |_| {});
    assert!(commands::keymap(&frames.ctx).is_some());
    check(&frames.ctx, Key::P, Modifiers { shift: true, ..ctrl });
}

/// A paste key after Cut or Copy under a key of the user's own in one input batch reads what that Cut or Copy put on
/// the clipboard, as after Ctrl+X, not the offer from before it.
#[test]
fn windows_paste_after_a_remapped_cut_or_copy_reads_what_it_published() {
    use craft::keymap::{CommandDef, CommandRef, Overrides, Scope};
    use craft::ui::runtime::commands::{self, AppCatalog, CommandInput};
    use craft::ui::testing::Frames;
    use egui::{Event, Key, Modifiers, ViewportId};

    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let press = |key, modifiers| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
    let stamp = |sequence| clipboard::ClipboardStamp { sequence, owner: Some(1), formats: None };
    for id in ["edit.cut", "edit.copy"] {
        let catalog =
            AppCatalog::new(vec![CommandDef::new(CommandRef::new(id), "Remapped", Scope::app())], 1).unwrap_or_else(|error| panic!("{error:?}"));
        let mut overrides = Overrides::default();
        assert!(overrides.insert(id, vec!["Cmd+Shift+K".into()]));
        let mut frames = Frames::new();
        frames.commands(CommandInput::new().catalog(catalog).overrides(Arc::new(overrides)));
        frames.frame(Vec::new(), |_| {});
        assert!(commands::keymap(&frames.ctx).is_some());

        let mut route = host_services::WindowsClipboardKeys::default();
        let (write, paste) = (press(Key::K, Modifiers { shift: true, ..ctrl }), press(Key::V, ctrl));
        let mut raw = egui::RawInput { events: vec![write.clone(), paste], ..Default::default() };
        let token = route.capture_native(ViewportId::ROOT, stamp(10));
        route.receive_native(&raw, &[eframe::NativeKeyToken { event_index: 1, token }]);
        let no_capture = || panic!("the paste key already has a receipt");
        assert!(route.route(&frames.ctx, &mut raw, |_| true, no_capture, |_| panic!("the paste must wait")).is_none());
        assert_eq!(raw.events, [write], "{id}");
        route.publication_finished(ViewportId::ROOT, Some(stamp(12)));
        frames.ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();

        let mut read = vec![];
        let mut raw = egui::RawInput::default();
        route.route(
            &frames.ctx,
            &mut raw,
            |_| true,
            no_capture,
            |offer| {
                read.push(offer.map(|offer| offer.sequence));
                Ok(None)
            },
        );
        assert_eq!(read, [Some(12)], "{id}");
    }
}

/// Ctrl+V bound to Copy is still a paste in a text field, which reads the clipboard the key was pressed with.
#[test]
fn a_windows_paste_key_bound_to_copy_keeps_its_receipt() {
    use craft::keymap::{CommandDef, CommandRef, Overrides, Scope};
    use craft::ui::runtime::commands::{AppCatalog, CommandInput};
    use craft::ui::testing::Frames;
    use egui::{Event, Key, Modifiers, ViewportId};

    let catalog =
        AppCatalog::new(vec![CommandDef::new(CommandRef::new("edit.copy"), "Remapped", Scope::app())], 1).unwrap_or_else(|error| panic!("{error:?}"));
    let mut overrides = Overrides::default();
    assert!(overrides.insert("edit.copy", vec!["Cmd+V".into()]));
    let mut frames = Frames::new();
    frames.commands(CommandInput::new().catalog(catalog).overrides(Arc::new(overrides)));
    frames.frame(Vec::new(), |_| {});

    let mut route = host_services::WindowsClipboardKeys::default();
    let modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let paste = Event::Key { key: Key::V, physical_key: Some(Key::V), pressed: true, repeat: false, modifiers };
    let mut raw = egui::RawInput { events: vec![paste], ..Default::default() };
    let token = route.capture_native(ViewportId::ROOT, clipboard::ClipboardStamp { sequence: 10, owner: Some(1), formats: None });
    route.receive_native(&raw, &[eframe::NativeKeyToken { event_index: 0, token }]);
    let mut read = vec![];
    route.route(
        &frames.ctx,
        &mut raw,
        |_| true,
        || panic!("the paste key already has a receipt"),
        |offer| {
            read.push(offer.map(|offer| offer.sequence));
            Ok(None)
        },
    );
    assert_eq!(read, [Some(10)]);
}

#[test]
fn windows_editor_paste_without_text_preserves_the_textless_request() {
    use egui::{Event, Key, Modifiers};

    let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
    let mut events = vec![Event::Key { key: Key::V, physical_key: Some(Key::V), pressed: true, repeat: false, modifiers: ctrl }];
    host_services::windows_clipboard_keys(&mut events, true, || None);
    assert!(matches!(events.as_slice(), [Event::PasteImage(image)] if image.pixels.is_empty()));
}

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
fn startup_titlebar_and_preferences_note_agree_on_override_precedence() {
    use craft::window::policy::Frame;
    use std::process::Command;

    const CHILD: &str = "VECTORCRAFT_TITLEBAR_PRECEDENCE_CHILD";
    if let Ok(case) = std::env::var(CHILD) {
        let read_env = |key: &str| std::env::var(key).ok();
        let backend = Backend::X11;
        let (decision, _) = window_frame::startup_titlebar(
            backend,
            true,
            |key| (key == "systemTitleBar").then_some(serde_json::Value::Bool(true)),
            read_env,
            |pref| decide_for(Prefix::new("VECTORCRAFT"), backend, pref),
        );
        let (forced, variable) = match case.as_str() {
            "shared" => (Some(true), Some("CRAFT_TITLEBAR")),
            "conflict" => (Some(false), Some("VECTORCRAFT_TITLEBAR")),
            "invalid" => (None, None),
            _ => panic!("unknown case {case}"),
        };
        assert_eq!(decision.overridden, forced);
        assert_eq!(matches!(decision.frame, Frame::Native), forced != Some(true));
        assert_eq!(window_frame::titlebar_variable(&decision, read_env), variable);
        return;
    }

    for (case, own) in [("shared", None), ("conflict", Some("desktop")), ("invalid", Some("unknown"))] {
        let mut child = Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", "tests::startup_titlebar_and_preferences_note_agree_on_override_precedence", "--nocapture"])
            .env(CHILD, case)
            .env("CRAFT_TITLEBAR", "app")
            .env_remove("VECTORCRAFT_TITLEBAR");
        if let Some(own) = own {
            child.env("VECTORCRAFT_TITLEBAR", own);
        }
        let output = child.output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
            "{case}: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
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
        let windows = Arc::new(craft::window::system::NoWindows);
        let spec = main_window_spec(desktop_shell_info(backend, false), windows, SystemReader::unwatched(), |_| Ok(())).frame(decision);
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
    let windows = Arc::new(craft::window::system::NoWindows);
    let spec = main_window_spec(desktop_shell_info(Backend::X11, false), windows, SystemReader::unwatched(), move |url: &str| {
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

/// The main window's interface takes reduced motion from the system reader it is installed with, also in an X11 window
/// whose scale carries the desktop's text size. The interface keeps that size and sets UI Scaling over it.
#[test]
fn the_main_window_follows_the_systems_reduced_motion() {
    use craft::behavior::MotionMode;
    use craft::ui::runtime::env::ScaleChoice;

    // Whether the system asks for reduced motion, the window's backend, and whether an X11 window's scale carries the
    // text size.
    let motion = |reduced: bool, backend: Backend, carried: bool| {
        let system = SystemReader::unwatched();
        system.report_reduced_motion(reduced);
        system.report_text_in_window(carried);
        let windows = Arc::new(craft::window::system::NoWindows);
        let ctx = egui::Context::default();
        craft::ui::install(&ctx, main_window_spec(desktop_shell_info(backend, false), windows, system, |_| Ok(()))).unwrap();
        let mut session = Session::new();
        session.execute("prefs.set", &serde_json::json!({"key": "uiScaling", "value": 1.5})).unwrap();
        let mut app = VectorcraftApp::new(session, Services::default());
        let mut motion = None;
        embed::before_input(&ctx, |out| {
            let input = app.frame_input(out);
            assert_eq!(input.root.scale_choice, ScaleChoice::OverWindow, "the text size stays in the window's scale");
            assert_eq!(input.root.scale.0, 1.5, "UI Scaling at 1.5");
            motion = Some(input.root.resolved(&ctx).motion);
            input
        });
        motion.expect("the frame got its root values")
    };
    assert_eq!(motion(true, Backend::Wayland, false), MotionMode::Reduced);
    assert_eq!(motion(false, Backend::Wayland, false), MotionMode::Full);
    assert_eq!(motion(true, Backend::X11, false), MotionMode::Reduced);
    assert_eq!(motion(true, Backend::X11, true), MotionMode::Reduced, "the window's scale carries the text size");
    assert_eq!(motion(false, Backend::X11, true), MotionMode::Full);
}

/// With User Interface › Contrast at System the main window's interface takes the contrast of the system reader it is
/// installed with, from its first frame. Standard and High do not read it.
#[test]
fn the_main_window_takes_the_systems_contrast_where_the_preference_asks_for_it() {
    use craft::platform::appearance::Contrast as Asked;
    use craft::theme::Contrast;

    // An X11 window whose scale carries the desktop's text size, as under GNOME and Cinnamon, reads it too.
    let shown = |saved: &str, asked: Option<Asked>| {
        let system = SystemReader::unwatched();
        system.report_text_in_window(true);
        if let Some(asked) = asked {
            system.report_contrast(asked);
        }
        let windows = Arc::new(craft::window::system::NoWindows);
        let ctx = egui::Context::default();
        craft::ui::install(&ctx, main_window_spec(desktop_shell_info(Backend::X11, false), windows, system, |_| Ok(()))).unwrap();
        let mut session = Session::new();
        session.execute("prefs.set", &serde_json::json!({"key": "uiContrast", "value": saved})).unwrap();
        let mut app = VectorcraftApp::new(session, Services::default());
        app.adopt_context(&ctx);
        let mut shown = None;
        embed::before_input(&ctx, |out| {
            let input = app.frame_input(out);
            shown = Some(input.root.resolved(&ctx).contrast);
            input
        });
        shown.expect("the frame got its root values")
    };
    assert_eq!(shown("system", Some(Asked::High)), Contrast::High);
    assert_eq!(shown("system", Some(Asked::Standard)), Contrast::Standard);
    assert_eq!(shown("system", None), Contrast::Standard, "no answer");
    assert_eq!(shown("standard", Some(Asked::High)), Contrast::Standard);
    assert_eq!(shown("high", Some(Asked::Standard)), Contrast::High);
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
    vectorcraft_ui_egui::parse_legacy(bytes).ok().map(|(settings, _)| *settings.ui)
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
    ("fh", "application/x-freehand"),
    ("fh3", "application/x-freehand"),
    ("fh4", "application/x-freehand"),
    ("fh5", "application/x-freehand"),
    ("fh7", "application/x-freehand"),
    ("fh8", "application/x-freehand"),
    ("fh9", "application/x-freehand"),
    ("fh10", "application/x-freehand"),
    ("fh11", "application/x-freehand"),
    ("ft8", "application/x-freehand"),
    ("ft9", "application/x-freehand"),
    ("ft10", "application/x-freehand"),
    ("ft11", "application/x-freehand"),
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

/// `prefix` + a byte (Unix) or an unpaired surrogate (Windows) that is not valid Unicode + `.svg`.
#[cfg(any(unix, windows))]
fn not_unicode_arg(prefix: &str) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt as _;
        std::ffi::OsString::from_vec([prefix.as_bytes(), b"\xff.svg"].concat())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt as _;
        let wide: Vec<u16> = prefix.encode_utf16().chain([0xD800]).chain(".svg".encode_utf16()).collect();
        std::ffi::OsString::from_wide(&wide)
    }
}

/// `read_command_line` over `args`, with no roots from the environment.
fn read_args(args: Vec<std::ffi::OsString>) -> (Result<CommandLine, std::process::ExitCode>, automation_args::AutomationArgs) {
    let mut control = automation_args::ControlArg::default();
    let mut roots = automation_args::AutomationArgs::new(None, None);
    let mut presentation = presentation::Overrides::default();
    (read_command_line(args.into_iter(), &mut control, &mut roots, &mut presentation), roots)
}

/// A window started with `--control <port>` alone makes a token of its own: a connection that does not send it first is
/// answered with a refusal, and its request does not reach the window.
#[test]
fn a_control_port_without_a_token_given_still_asks_every_connection_for_one() {
    use std::io::{BufRead as _, Write as _};
    let mut control = automation_args::ControlArg::default();
    assert_eq!(control.consume("--control=0", &mut std::iter::empty()), Ok(true));
    // Not `control_channel`, which also reads the environment of the test run.
    let (port, token) = token_of(&control.options()).unwrap();
    let (_, token) = token.expect("a token");
    assert!(craft::automation::security::validate_token(&token).is_ok(), "the token is one a connection has to know");
    let host = craft::ui::runtime::windows::WindowHost::of(&egui::Context::default());
    let (requests, listening) = server::listen(port.unwrap(), token, host).unwrap();
    let mut stream = std::net::TcpStream::connect(listening.addr).unwrap();
    // Only stops a hung test.
    stream.set_read_timeout(Some(std::time::Duration::from_secs(60))).unwrap();
    writeln!(stream, r#"{{"id": 1, "method": "app.quit", "params": {{}}}}"#).unwrap();
    let mut reply = String::new();
    std::io::BufReader::new(&stream).read_line(&mut reply).unwrap();
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!((&reply["ok"], &reply["error"]), (&serde_json::json!(false), &serde_json::json!("authentication required")));
    assert!(requests.try_recv().is_err(), "the request did not reach the window");

    // A token that is no token is an error, so the window does not open with a port anyone could use.
    assert_eq!(control.consume("--control-token=short", &mut std::iter::empty()), Ok(true));
    let refusal = craft::automation::security::validate_token("short").unwrap_err().to_string();
    assert_eq!(token_of(&control.options()), Err(refusal));
}

#[cfg(any(unix, windows))]
#[test]
fn a_file_name_that_is_not_unicode_is_set_aside_and_the_other_files_still_open() {
    let args = vec!["a.svg".into(), not_unicode_arg("b"), "--".into(), not_unicode_arg("-c"), "-d.svg".into()];
    let Ok(command_line) = read_args(args).0 else { panic!("the command line was refused") };
    assert_eq!(command_line.files, ["a.svg", "-d.svg"]);
    assert_eq!(command_line.not_unicode, ["b\u{FFFD}.svg", "-c\u{FFFD}.svg"]);
}

#[test]
fn a_file_name_with_a_replacement_character_is_an_ordinary_file() {
    let Ok(command_line) = read_args(vec!["b\u{FFFD}.svg".into()]).0 else { panic!("the command line was refused") };
    assert_eq!(command_line.files, ["b\u{FFFD}.svg"]);
    assert!(command_line.not_unicode.is_empty());
}

#[cfg(any(unix, windows))]
#[test]
fn an_option_or_option_value_that_is_not_unicode_is_refused() {
    assert!(read_args(vec!["--automation-read-root".into(), not_unicode_arg("/r")]).0.is_err(), "a root that is not Unicode was accepted");
    let mut inline = std::ffi::OsString::from("--automation-read-root=");
    inline.push(not_unicode_arg("/r"));
    assert!(read_args(vec![inline]).0.is_err(), "an inline root that is not Unicode was accepted");
    assert!(read_args(vec!["--control-token".into(), not_unicode_arg("t")]).0.is_err(), "a token that is not Unicode was accepted");
    assert!(read_args(vec![not_unicode_arg("-x")]).0.is_err(), "an option that is not Unicode was taken as a file");
    // The same root in Unicode is accepted, so the refusals above come from the encoding.
    let (result, roots) = read_args(vec!["--automation-read-root".into(), "/r.svg".into()]);
    assert!(result.is_ok());
    assert_eq!(roots.read_roots, [std::path::PathBuf::from("/r.svg")]);
}

/// A start on other graphics than the last one keeps the notice about a saved preference that could not be read.
#[cfg(feature = "wgpu")]
#[test]
fn a_graphics_notice_keeps_the_notice_about_saved_preferences() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), vectorcraft_ui_egui::Services::default());
    app.ui.engine_prefs = serde_json::json!({"lockGuidesByDefault": "yes"});
    vectorcraft_ui_egui::prefs_dialog::restore(&mut app);
    let preferences = app.ui.status.clone();
    assert!(!preferences.is_empty());

    tell_graphics_start(&mut app, "Second GPU", false, &[], false, None);
    assert_eq!(app.ui.status, preferences, "a start on the graphics it tries first adds nothing");

    let skipped = ["first".to_owned()];
    let adapter = gpu::Crash::Adapter { key: "first".into(), name: "First GPU".into() };
    let starts: [(bool, &[String], bool, Option<&gpu::Crash>); _] = [
        (true, &skipped, false, Some(&adapter)),
        (false, &skipped, false, Some(&adapter)),
        (false, &skipped, true, None),
        (false, &[], false, Some(&adapter)),
        (false, &[], false, Some(&gpu::Crash::Listing)),
    ];
    let mut told = Vec::new();
    for (software, skipped, chosen_gpu, crash) in starts {
        app.status(preferences.clone());
        tell_graphics_start(&mut app, "Second GPU", software, skipped, chosen_gpu, crash);
        let graphics = app.ui.status.strip_suffix(&format!("; {preferences}")).unwrap_or_else(|| panic!("{}", app.ui.status));
        assert!(graphics.contains("Second GPU"), "{graphics}");
        told.push(graphics.to_owned());
    }
    // A start that draws on the CPU says so, whatever else was left out; then come the skipped processors.
    let [software, tried, tried_chosen, crashed, listing] = told.as_slice() else { panic!("{told:?}") };
    assert!(software.contains(gpu::NEEDS), "{software}");
    assert!(!tried.contains("First GPU") && !tried.contains("Automatic"), "{tried}");
    assert!(tried_chosen.contains("Automatic"), "{tried_chosen}");
    assert!(crashed.contains("First GPU"), "{crashed}");
    assert!(listing.contains("with OpenGL alone"), "{listing}");
}

/// The files an earlier start could not hand over are named as lost before the start's other notices.
#[test]
fn lost_files_are_told_before_the_other_notices() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), vectorcraft_ui_egui::Services::default());
    app.status("Another notice");
    tell_lost_files(&mut app, None);
    assert_eq!(app.ui.status, "Another notice");
    tell_lost_files(&mut app, Some("disk full"));
    assert!(app.ui.status.contains("(disk full)") && app.ui.status.ends_with("; Another notice"), "{}", app.ui.status);
}

#[test]
fn paths_that_are_not_unicode_are_reported_as_one_failed_open() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), vectorcraft_ui_egui::Services::default());
    // The status text includes the full path when the folder name contains invalid Unicode.
    report_not_unicode(&mut app, &["/folder\u{FFFD}/b.svg".to_owned()]);
    assert!(app.ui.status.contains("/folder\u{FFFD}/b.svg") && app.ui.status.contains(NOT_UNICODE), "{}", app.ui.status);

    let first = "/c\u{FFFD}.svg";
    let second = "/d\u{FFFD}.svg";
    report_not_unicode(&mut app, &[first.to_owned(), second.to_owned()]);
    assert!(app.ui.status.contains(first) && app.ui.status.contains(second), "{}", app.ui.status);

    let status = app.ui.status.clone();
    report_not_unicode(&mut app, &[]);
    assert_eq!(app.ui.status, status);
}
