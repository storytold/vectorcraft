//! Preferences › AI Integrations › Connect an AI App: the command that registers this install's `vectorcraft-cli mcp`
//! with an MCP client, and buttons that copy it and the JSON for clients set up in a file
//! ([`AgentSetup`]). It changes no preference and writes no other app's settings.

use craft::theme::TypeRole;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Lazy, Politeness, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::text::SelectableText;

use super::PrefsWindow;
use crate::VectorcraftApp;
use crate::agents::AgentSetup;

/// What the last press of a copy button did: the line that says what was copied, in English, or the clipboard's error.
pub(super) type Copied = Result<&'static str, String>;

type CopySetup = (fn(&AgentSetup) -> String, &'static str);

/// Shows the section. A copy reaches the clipboard at once, and the line that says so scrolls into view; one an agent's
/// input asks for is dropped, and says nothing.
pub(super) fn show(app: &mut VectorcraftApp, w: &mut PrefsWindow, ui: &mut egui::Ui) {
    let Some(setup) = app.agents.as_mut().map(|agents| agents.setup()) else { return };
    Stack::new().id_salt("prefs-agent-setup").label(tl!("Connect an AI App")).fill_width().show(ui, |ui, _| {
        Text::new(tl!("Connect an AI App")).role(TypeRole::BodyStrong).show(ui);
        let setup = match &setup {
            Ok(setup) => setup,
            Err(problem) => {
                Text::new(problem.text()).shade(Shade::Muted).show(ui);
                return;
            }
        };
        Text::new(tl!(
            "Run the setup command in a terminal to add VectorCraft to Claude Code. For an AI app that lists its MCP servers in a JSON file, copy the JSON configuration into that file."
        ))
        .shade(Shade::Muted)
        .show(ui);
        if setup.in_app_image() {
            Text::new(tl!(
                "An update can change the name of the AppImage file. If it does, close VectorCraft and open the renamed file. Then run “claude mcp remove --scope user vectorcraft” and the new setup command. In an AI app's JSON file, replace the vectorcraft entry with the one from the new JSON configuration."
            ))
            .shade(Shade::Muted)
            .show(ui);
        }
        let command = setup.command();
        SelectableText::new(tl!("Setup Command"), &command).mono().multiline().show(ui);
        let mut copy: Option<CopySetup> = None;
        Row::new().wrap(true).show(ui, |ui, _| {
            if Button::new(tl!("Copy Setup Command")).show(ui).clicked() {
                copy = Some((AgentSetup::command, tl_later!("Setup command copied.")));
            }
            if Button::new(tl!("Copy JSON Configuration")).show(ui).clicked() {
                copy = Some((AgentSetup::json, tl_later!("JSON configuration copied.")));
            }
        });
        let pressed = copy.is_some();
        if let Some((text, done)) = copy {
            // Without a setup any more, nothing is copied, and the next frame says why.
            let Some(Ok(setup)) = app.agents.as_mut().map(|agents| agents.checked_setup()) else {
                w.agent_setup_copied = None;
                ui.ctx().request_repaint();
                return;
            };
            w.agent_setup_copied = app.copy_text_now(&text(&setup)).map(|written| written.then_some(done)).transpose();
        }
        let Some(copied) = &w.agent_setup_copied else { return };
        let notice = match copied {
            Ok(done) => Notice::new(Tone::Neutral, tl!(*done)).announce(Politeness::Polite),
            Err(e) => {
                let message = crate::i18n::fmt(tl!("Couldn't copy to the system clipboard: {error}"), &[("error", e)]);
                Notice::new(Tone::Bad, message).announce(Politeness::Assertive)
            }
        };
        // The line is the last thing on the page, below the view in a short window.
        Lazy::new("prefs-agent-setup-copied", 0.0).reveal(pressed).mark(ui);
        notice.layout(NoticeLayout::Inline).show(ui);
    });
}
