//! The Type tool's text part: the framework's editor part (`Input::Editor`) over the engine tool's caret.
//!
//! The framework's IME engine owns the route, the composition guard and the reset; this component feeds what it
//! delivers (typing, marked text, deletions around the caret, moves, edits) to the engine tool one input at a time, in
//! arrival order, and reports whether the tool still shows marked text so the engine interrupts a composition the tool
//! ended. The caret itself is still drawn by the tool's overlay.

use std::collections::HashSet;

// PLAN: assumed `craft = { workspace = true }` in this crate's Cargo.toml (owner: hub-w1); `craft_ui` does not re-export
// the editor input types, so they come through the `craft::behavior` facade.
use craft::behavior::{
    EditCommand, EditorInput, Granularity, Metrics, MoveMods, NavMove, PartKey, PressPhase, Sense, SurroundingUnit as ImeUnit, TextPos,
};
use craft::keymap::{Binding, Chord, CommandDef, CommandRef, KeyInput, Layout, Overrides, Trigger};
use craft::ui::contract::{
    CommandSet, Commands as _, Common, Component, Cx, EditorStep, Focus as _, MeasureCx, NoValue, Outcome, PaintUi, PartsCx, Props as _,
    Remember as _, Role, Show as _,
};
use craft::ui::primitives::{EditorPurpose, EditorState};
use craft::ui::runtime::focus::{self, FocusTarget, KeyUse};
use craft::ui::runtime::overlay;
use craft::ui::runtime::pending::Pending;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::style::{ComponentStyle, StyleCx};
use egui::{Rect, Response, Vec2};
use serde_json::json;
use vectorcraft_engine::ViewInfo;
use vectorcraft_tools::{Mods, SurroundingUnit, ToolKey};

use crate::VectorcraftApp;
// PLAN: assumed `toggle_face(app, Face) -> Result<Value, String>` and `Face` from `panels::character` (ty.S10).
use crate::panels::character::{Face, copy_or_cut_text, text_copy, text_key, text_paste, toggle_face};

/// The part key of the editor part.
const EDITOR: PartKey = PartKey::new("editor");

/// The commands of a Type session: the commit chord, the formatting toggles, the characters Alt chords type on
/// Windows and Linux, and the Type tool's app commands. They sit in a typing scope so they reach the editor before an
/// app shortcut on the same chord and run while it types, where no other shortcut does. Option types these characters
/// natively on macOS, so they have no default there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, CommandSet)]
#[command(prefix = "typeEditor", scope = "typeEditor", typing)]
#[non_exhaustive]
pub(crate) enum TypeEditorCommand {
    /// Commit the text and keep it.
    #[command(label = "Commit Text", default = "Cmd+Enter")]
    Commit,
    /// Toggle the bold face.
    #[command(label = "Bold", default = "Cmd+Shift+B")]
    Bold,
    /// Toggle the italic face.
    #[command(label = "Italic", default = "Cmd+Shift+I")]
    Italic,
    /// Type a bullet.
    #[command(label = "Type Bullet", default = "Alt+8", no_default_on = "mac")]
    Bullet,
    /// Type a copyright sign.
    #[command(label = "Type Copyright Sign", default = "Alt+G", no_default_on = "mac")]
    Copyright,
    /// Type an ellipsis.
    #[command(label = "Type Ellipsis", default = "Alt+;", no_default_on = "mac")]
    Ellipsis,
    /// Type a paragraph sign.
    #[command(label = "Type Paragraph Sign", default = "Alt+7", no_default_on = "mac")]
    Paragraph,
    /// Type a section sign.
    #[command(label = "Type Section Sign", default = "Alt+6", no_default_on = "mac")]
    Section,
    /// Type a trademark sign.
    #[command(label = "Type Trademark Sign", default = "Alt+2", no_default_on = "mac")]
    Trademark,
    /// Type a registered sign.
    #[command(label = "Type Registered Sign", default = "Alt+R", no_default_on = "mac")]
    Registered,
    /// Type an en dash.
    #[command(label = "Type En Dash", default = "Alt+-", no_default_on = "mac")]
    EnDash,
    /// Type an em dash.
    #[command(label = "Type Em Dash", default = "Alt+Shift+-", no_default_on = "mac")]
    EmDash,
    /// Type an opening double quote.
    #[command(label = "Type Opening Double Quote", default = "Alt+[", no_default_on = "mac")]
    OpenDoubleQuote,
    /// Type a closing double quote.
    #[command(label = "Type Closing Double Quote", default = "Alt+Shift+[", no_default_on = "mac")]
    CloseDoubleQuote,
    /// Type an opening single quote.
    #[command(label = "Type Opening Single Quote", default = "Alt+]", no_default_on = "mac")]
    OpenSingleQuote,
    /// Type a closing single quote.
    #[command(label = "Type Closing Single Quote", default = "Alt+Shift+]", no_default_on = "mac")]
    CloseSingleQuote,
    // The Type tool's app commands ([`APP_COMMANDS`]), whose keys work while it types; their chords are the app
    // command's ([`app_keys`]).
    #[command(label = "Show Hidden Characters")]
    HiddenCharacters,
    #[command(label = "Align left")]
    AlignLeft,
    #[command(label = "Align center")]
    AlignCenter,
    #[command(label = "Align right")]
    AlignRight,
    #[command(label = "Justify with last line aligned left")]
    JustifyLeft,
    #[command(label = "Justify all lines")]
    JustifyAll,
    #[command(label = "Highlight Font Name")]
    HighlightFontName,
    #[command(label = "Highlight Kerning")]
    HighlightKerning,
    #[command(label = "Underline")]
    Underline,
    #[command(label = "Superscript")]
    Superscript,
    #[command(label = "Subscript")]
    Subscript,
    #[command(label = "Toggle Line Composer")]
    LineComposer,
    #[command(label = "Hyphenate")]
    Hyphenate,
    #[command(label = "Increase Font Size")]
    SizeIncrease,
    #[command(label = "Decrease Font Size")]
    SizeDecrease,
    #[command(label = "Increase Font Size by Five Steps")]
    SizeIncreaseByFive,
    #[command(label = "Decrease Font Size by Five Steps")]
    SizeDecreaseByFive,
    #[command(label = "Reset Tracking and Kerning")]
    ResetTracking,
    #[command(label = "Reset Horizontal Scale")]
    ResetHorizontalScale,
    #[command(label = "Create Outlines")]
    CreateOutlines,
    #[command(label = "UPPERCASE")]
    UpperCase,
    #[command(label = "lowercase")]
    LowerCase,
    #[command(label = "Title Case")]
    TitleCase,
    #[command(label = "Sentence case")]
    SentenceCase,
    #[command(label = "6 pt")]
    Size6,
    #[command(label = "8 pt")]
    Size8,
    #[command(label = "9 pt")]
    Size9,
    #[command(label = "10 pt")]
    Size10,
    #[command(label = "11 pt")]
    Size11,
    #[command(label = "12 pt")]
    Size12,
    #[command(label = "14 pt")]
    Size14,
    #[command(label = "18 pt")]
    Size18,
    #[command(label = "24 pt")]
    Size24,
    #[command(label = "30 pt")]
    Size30,
    #[command(label = "36 pt")]
    Size36,
    #[command(label = "48 pt")]
    Size48,
    #[command(label = "60 pt")]
    Size60,
    #[command(label = "72 pt")]
    Size72,
    #[command(label = "Bullet")]
    InsertBullet,
    #[command(label = "Copyright Symbol")]
    InsertCopyright,
    #[command(label = "Ellipsis")]
    InsertEllipsis,
    #[command(label = "Paragraph Symbol")]
    InsertParagraph,
    #[command(label = "Registered Trademark Symbol")]
    InsertRegistered,
    #[command(label = "Section Symbol")]
    InsertSection,
    #[command(label = "Trademark Symbol")]
    InsertTrademark,
    #[command(label = "Em Dash")]
    InsertEmDash,
    #[command(label = "En Dash")]
    InsertEnDash,
    #[command(label = "Discretionary Hyphen")]
    InsertDiscretionaryHyphen,
    #[command(label = "Nonbreaking Hyphen")]
    InsertNonBreakingHyphen,
    #[command(label = "Double Left Quotation Marks")]
    InsertDoubleLeftQuote,
    #[command(label = "Double Right Quotation Marks")]
    InsertDoubleRightQuote,
    #[command(label = "Single Left Quotation Mark")]
    InsertSingleLeftQuote,
    #[command(label = "Single Right Quotation Mark")]
    InsertSingleRightQuote,
    #[command(label = "Em Space")]
    InsertEmSpace,
    #[command(label = "En Space")]
    InsertEnSpace,
    #[command(label = "Hair Space")]
    InsertHairSpace,
    #[command(label = "Sixth Space")]
    InsertSixthSpace,
    #[command(label = "Thin Space")]
    InsertThinSpace,
    #[command(label = "Nonbreaking Space")]
    InsertNonBreakingSpace,
    #[command(label = "Figure Space")]
    InsertFigureSpace,
    #[command(label = "Punctuation Space")]
    InsertPunctuationSpace,
    #[command(label = "Third Space")]
    InsertThirdSpace,
    #[command(label = "Quarter Space")]
    InsertQuarterSpace,
    #[command(label = "Forced Line Break")]
    InsertForcedLineBreak,
    #[command(label = "Tab")]
    InsertTab,
    /// Step the type with the Left arrow: the editor's key table reads Option+Left and Option+Right as word moves on
    /// macOS and gives Alt+Up and Alt+Down no move, so the Alt+arrow chords are commands and reach the tool with Alt.
    #[command(
        label = "Step Type Spacing Left",
        default = "Alt+Left",
        default = "Alt+Shift+Left",
        default = "Cmd+Alt+Left",
        default = "Cmd+Alt+Shift+Left"
    )]
    StepLeft,
    #[command(
        label = "Step Type Spacing Right",
        default = "Alt+Right",
        default = "Alt+Shift+Right",
        default = "Cmd+Alt+Right",
        default = "Cmd+Alt+Shift+Right"
    )]
    StepRight,
    #[command(label = "Step Type Spacing Up", default = "Alt+Up", default = "Alt+Shift+Up", default = "Cmd+Alt+Up", default = "Cmd+Alt+Shift+Up")]
    StepUp,
    #[command(
        label = "Step Type Spacing Down",
        default = "Alt+Down",
        default = "Alt+Shift+Down",
        default = "Cmd+Alt+Down",
        default = "Cmd+Alt+Shift+Down"
    )]
    StepDown,
}

/// The entry key (`crate::keymap::command_of`) of the app command each of the Type tool's commands in
/// [`TypeEditorCommand`] runs: production ran their chords while the tool typed, where a text field runs no shortcut
/// (`TypingRule::AllWait`).
// shortcut: only the Type tool's commands with a default chord and the items of Type › Change Case, Size and the Insert
// submenus, which act on the selected characters or at the caret, are here; a chord the user gives another type command
// runs only outside typing, add it here if that is asked for.
const APP_COMMANDS: [(TypeEditorCommand, &str); 65] = [
    (TypeEditorCommand::HiddenCharacters, "type.hiddenCharacters"),
    (TypeEditorCommand::AlignLeft, "type.alignLeft"),
    (TypeEditorCommand::AlignCenter, "type.alignCenter"),
    (TypeEditorCommand::AlignRight, "type.alignRight"),
    (TypeEditorCommand::JustifyLeft, "type.justifyLeft"),
    (TypeEditorCommand::JustifyAll, "type.justifyAll"),
    (TypeEditorCommand::HighlightFontName, "type.highlightFontName"),
    (TypeEditorCommand::HighlightKerning, "type.highlightKerning"),
    (TypeEditorCommand::Underline, "type.underline"),
    (TypeEditorCommand::Superscript, "type.superscript"),
    (TypeEditorCommand::Subscript, "type.subscript"),
    (TypeEditorCommand::LineComposer, "type.lineComposer"),
    (TypeEditorCommand::Hyphenate, "type.hyphenate"),
    (TypeEditorCommand::SizeIncrease, "type.size.increase"),
    (TypeEditorCommand::SizeDecrease, "type.size.decrease"),
    (TypeEditorCommand::SizeIncreaseByFive, "type.size.increaseByFive"),
    (TypeEditorCommand::SizeDecreaseByFive, "type.size.decreaseByFive"),
    (TypeEditorCommand::ResetTracking, "type.resetTracking"),
    (TypeEditorCommand::ResetHorizontalScale, "type.resetHorizontalScale"),
    (TypeEditorCommand::CreateOutlines, "type.createOutlines"),
    (TypeEditorCommand::UpperCase, r#"type.changeCase {"case":"upper"}"#),
    (TypeEditorCommand::LowerCase, r#"type.changeCase {"case":"lower"}"#),
    (TypeEditorCommand::TitleCase, r#"type.changeCase {"case":"title"}"#),
    (TypeEditorCommand::SentenceCase, r#"type.changeCase {"case":"sentence"}"#),
    (TypeEditorCommand::Size6, r#"text.setStyle {"size":6}"#),
    (TypeEditorCommand::Size8, r#"text.setStyle {"size":8}"#),
    (TypeEditorCommand::Size9, r#"text.setStyle {"size":9}"#),
    (TypeEditorCommand::Size10, r#"text.setStyle {"size":10}"#),
    (TypeEditorCommand::Size11, r#"text.setStyle {"size":11}"#),
    (TypeEditorCommand::Size12, r#"text.setStyle {"size":12}"#),
    (TypeEditorCommand::Size14, r#"text.setStyle {"size":14}"#),
    (TypeEditorCommand::Size18, r#"text.setStyle {"size":18}"#),
    (TypeEditorCommand::Size24, r#"text.setStyle {"size":24}"#),
    (TypeEditorCommand::Size30, r#"text.setStyle {"size":30}"#),
    (TypeEditorCommand::Size36, r#"text.setStyle {"size":36}"#),
    (TypeEditorCommand::Size48, r#"text.setStyle {"size":48}"#),
    (TypeEditorCommand::Size60, r#"text.setStyle {"size":60}"#),
    (TypeEditorCommand::Size72, r#"text.setStyle {"size":72}"#),
    (TypeEditorCommand::InsertBullet, r#"type.insert {"char":"bullet"}"#),
    (TypeEditorCommand::InsertCopyright, r#"type.insert {"char":"copyright"}"#),
    (TypeEditorCommand::InsertEllipsis, r#"type.insert {"char":"ellipsis"}"#),
    (TypeEditorCommand::InsertParagraph, r#"type.insert {"char":"paragraph"}"#),
    (TypeEditorCommand::InsertRegistered, r#"type.insert {"char":"registered"}"#),
    (TypeEditorCommand::InsertSection, r#"type.insert {"char":"section"}"#),
    (TypeEditorCommand::InsertTrademark, r#"type.insert {"char":"trademark"}"#),
    (TypeEditorCommand::InsertEmDash, r#"type.insert {"char":"emDash"}"#),
    (TypeEditorCommand::InsertEnDash, r#"type.insert {"char":"enDash"}"#),
    (TypeEditorCommand::InsertDiscretionaryHyphen, r#"type.insert {"char":"discretionaryHyphen"}"#),
    (TypeEditorCommand::InsertNonBreakingHyphen, r#"type.insert {"char":"nonBreakingHyphen"}"#),
    (TypeEditorCommand::InsertDoubleLeftQuote, r#"type.insert {"char":"doubleLeftQuote"}"#),
    (TypeEditorCommand::InsertDoubleRightQuote, r#"type.insert {"char":"doubleRightQuote"}"#),
    (TypeEditorCommand::InsertSingleLeftQuote, r#"type.insert {"char":"singleLeftQuote"}"#),
    (TypeEditorCommand::InsertSingleRightQuote, r#"type.insert {"char":"singleRightQuote"}"#),
    (TypeEditorCommand::InsertEmSpace, r#"type.insert {"char":"emSpace"}"#),
    (TypeEditorCommand::InsertEnSpace, r#"type.insert {"char":"enSpace"}"#),
    (TypeEditorCommand::InsertHairSpace, r#"type.insert {"char":"hairSpace"}"#),
    (TypeEditorCommand::InsertSixthSpace, r#"type.insert {"char":"sixthSpace"}"#),
    (TypeEditorCommand::InsertThinSpace, r#"type.insert {"char":"thinSpace"}"#),
    (TypeEditorCommand::InsertNonBreakingSpace, r#"type.insert {"char":"nonBreakingSpace"}"#),
    (TypeEditorCommand::InsertFigureSpace, r#"type.insert {"char":"figureSpace"}"#),
    (TypeEditorCommand::InsertPunctuationSpace, r#"type.insert {"char":"punctuationSpace"}"#),
    (TypeEditorCommand::InsertThirdSpace, r#"type.insert {"char":"thirdSpace"}"#),
    (TypeEditorCommand::InsertQuarterSpace, r#"type.insert {"char":"quarterSpace"}"#),
    (TypeEditorCommand::InsertForcedLineBreak, r#"type.insert {"char":"forcedLineBreak"}"#),
    (TypeEditorCommand::InsertTab, r#"type.insert {"char":"tab"}"#),
];

/// Each of the Type tool's commands with the chords of its app command among `defs`, the user's own (`overrides`)
/// included, for the catalog's `replace_defaults`: a chord moved or taken away moves with it. A chord the user gives
/// to one of the editor's own commands is that command's while the tool types ([`own_keys`]).
pub(crate) fn app_keys(defs: &[CommandDef], overrides: &Overrides) -> Vec<(&'static str, Vec<Binding>)> {
    // A set can spell a key with params its own way (`type.changeCase {"case": "upper"}`), which the keymap reads too.
    let respelled = |id: &str| {
        let same = |key: &str| key.contains(' ') && CommandRef::parse_key(key).is_some_and(|command| command.key_text() == id);
        overrides.iter().find(|(key, _)| same(key)).map(|(_, texts)| texts)
    };
    // A set can name the app command's own scope (`Application: Alt+K`); the Type tool's command has another.
    let without_app = |binding: Binding| match &binding.scope {
        Some(scope) if scope.is_app() => Binding::new(binding.trigger),
        _ => binding,
    };
    let platform = crate::keymap::platform();
    let own = own_keys(overrides);
    // A default in a scope makes the keymap know that scope, so a binding in an unknown one stays out of the defaults.
    let given = |texts: &[String]| -> Vec<Binding> { crate::keymap::usable_bindings(texts, platform).map(without_app).collect() };
    let defaults = |id: &str| defs.iter().find(|def| def.command.key_text() == id).map(|def| def.defaults.clone()).unwrap_or_default();
    APP_COMMANDS
        .iter()
        .map(|(command, id)| {
            // The keymap keeps a command's defaults when it can use none of its entry's texts, and an empty entry clears them.
            let mut keys = match overrides.get(id).or_else(|| respelled(id)) {
                Some(texts) => Some(given(texts)).filter(|keys| !keys.is_empty() || texts.is_empty()).unwrap_or_else(|| defaults(id)),
                None => defaults(id),
            };
            keys.retain(|binding| !own.contains(&binding.trigger.effective(platform)));
            (command.id(), keys)
        })
        .collect()
}

/// The shortcuts, as [`Trigger::effective`] gives them on this platform, that `overrides` give to the editor's own
/// commands (Step, Commit) while the tool types, without the ones the keymap drops.
pub(crate) fn own_keys(overrides: &Overrides) -> HashSet<Trigger> {
    let platform = crate::keymap::platform();
    // A chord a set gives such a command in another scope is free while the tool types.
    let while_typing = |binding: &Binding| binding.scope.as_ref().is_none_or(|scope| scope.as_str() == TYPE_EDITOR_SCOPE.name());
    let (defs, no_default) = (TypeEditorCommand::defs().unwrap_or_default(), TypeEditorCommand::no_default_on());
    let mut own = HashSet::new();
    let is_own = |command: &CommandRef| command.id.starts_with(TYPE_EDITOR_SCOPE.name()) && copied_command(command).is_none();
    for (command, texts) in crate::keymap::read_entries(overrides).filter(|(command, _)| is_own(command)) {
        let Some(def) = defs.iter().find(|def| def.command.key() == command.key()) else { continue };
        let has_defaults = !no_default.contains(&(def.command.id.as_str(), platform));
        let is_default = |trigger: &Trigger| has_defaults && def.defaults.iter().any(|default| default.trigger.effective(platform) == *trigger);
        let bindings = crate::keymap::usable_bindings(texts, platform).filter(|binding| !binding.trigger.is_hold());
        let given: HashSet<Trigger> = bindings.filter(while_typing).map(|binding| binding.trigger.effective(platform)).collect();
        // An entry of several shortcuts lists the defaults the command kept too, which the user did not choose over an app
        // command. The only shortcut of an entry, also when the entry lists it twice, is the user's choice.
        let only = given.len() == 1;
        own.extend(given.into_iter().filter(|trigger| only || !is_default(trigger)));
    }
    own
}

/// Whether the Type tool types, with no text field focused, in a set that has a shortcut of its own for one of the tool's
/// commands: the native menu bar then leaves [`own_keys`] to the tool.
pub(crate) fn keeps_own_keys(app: &VectorcraftApp) -> bool {
    let field = || app.ui_ctx.as_ref().is_some_and(|ctx| WindowHost::of(ctx).typing());
    app.session.tool_wants_text() && app.shortcut_overrides.iter().any(|(key, _)| key.starts_with(TYPE_EDITOR_SCOPE.name())) && !field()
}

/// The entry key of the app command that `command` is the Type tool's copy of ([`APP_COMMANDS`]), `None` for any other
/// command. A copy has its app command's shortcut and none of its own, so Keyboard Shortcuts lists the app command alone.
pub(crate) fn copied_command(command: &CommandRef) -> Option<&'static str> {
    TypeEditorCommand::from_ref(command)?.app_command()
}

// PLAN: `#[command(scope = ..)]` takes a string literal, so the scope is named here once and the set's own constant is
// the source.
/// The scope of [`TypeEditorCommand`].
pub(crate) const TYPE_EDITOR_SCOPE: craft::ui::runtime::commands::CommandScope = <TypeEditorCommand as CommandSet>::SCOPE;

impl TypeEditorCommand {
    /// The arrow key of a command that steps the type (kerning or tracking, leading, baseline shift), which the tool
    /// reads with Alt held; `None` for the other commands.
    fn step_key(self) -> Option<ToolKey> {
        Some(match self {
            Self::StepLeft => ToolKey::Left,
            Self::StepRight => ToolKey::Right,
            Self::StepUp => ToolKey::Up,
            Self::StepDown => ToolKey::Down,
            _ => return None,
        })
    }

    /// The character the command types, with the text its key types without Alt; `None` for the other commands.
    fn character(self) -> Option<(char, &'static str)> {
        Some(match self {
            Self::Bullet => ('\u{2022}', "8"),
            Self::Copyright => ('\u{00A9}', "gG"),
            Self::Ellipsis => ('\u{2026}', ";"),
            Self::Paragraph => ('\u{00B6}', "7"),
            Self::Section => ('\u{00A7}', "6"),
            Self::Trademark => ('\u{2122}', "2"),
            Self::Registered => ('\u{00AE}', "rR"),
            Self::EnDash => ('\u{2013}', "-"),
            Self::EmDash => ('\u{2014}', "_"),
            Self::OpenDoubleQuote => ('\u{201C}', "["),
            Self::CloseDoubleQuote => ('\u{201D}', "{"),
            Self::OpenSingleQuote => ('\u{2018}', "]"),
            Self::CloseSingleQuote => ('\u{2019}', "}"),
            _ => return None,
        })
    }

    /// The app command the command runs, `None` for the editor's own.
    pub(crate) fn app_command(self) -> Option<&'static str> {
        APP_COMMANDS.iter().find(|(command, _)| *command == self).map(|(_, id)| *id)
    }
}

/// Before the keys read a window's input while the Type tool types in it: the press of a chord that types a character
/// goes when the text that came with it is other than its key's own (Alt+G typing ğ on a Turkish layout), so that text
/// is typed as it came, as production typed what the layout typed; with its key's own text or none it types its
/// character. An input method's text after the press is typed whatever the press binds.
pub(crate) fn keep_layout_text(app: &VectorcraftApp, ctx: &egui::Context, raw: &mut egui::RawInput, mut removed: impl FnMut(usize)) {
    let platform = crate::keymap::platform();
    let host = WindowHost::of(ctx);
    if platform.is_mac() || !app.session.tool_wants_text() || raw.viewport_id != host.key_window() || !host.typing() {
        return;
    }
    let chords: Vec<(Chord, &str)> = TypeEditorCommand::defs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|def| {
            let (_, own) = TypeEditorCommand::from_ref(&def.command)?.character()?;
            Some(def.defaults.into_iter().filter_map(move |b| Some((b.trigger.chord()?, own))))
        })
        .flatten()
        .collect();
    let layout = Layout::default();
    let events = &raw.events;
    let own_of = |e: &egui::Event| {
        let input = KeyInput::from_egui(e, platform).filter(|_| matches!(e, egui::Event::Key { pressed: true, .. }))?;
        layout.candidates(&input).iter().find_map(|c| chords.iter().find(|(chord, _)| chord == c).map(|(_, own)| *own))
    };
    let dropped: Vec<bool> = events
        .iter()
        .enumerate()
        .map(|(j, e)| {
            own_of(e).is_some_and(|own| {
                matches!(events.get(j + 1), Some(egui::Event::Text(t)) if !t.is_empty() && !(t.chars().count() == 1 && own.contains(t.as_str())))
            })
        })
        .collect();
    let mut dropped = dropped.into_iter().enumerate();
    raw.events.retain(|_| {
        if let Some((index, true)) = dropped.next() {
            removed(index);
            return false;
        }
        true
    });
}

/// End an IME composition outside the IME (a click away, the editor losing the keys): the marked text stays as typed.
/// The framework interrupts and discards the OS composition once the part reports `composing = false`.
pub(crate) fn keep_marked_text(app: &mut VectorcraftApp) {
    let Some(m) = app.ime_marked.take() else { return };
    if app.session.tool_composing() && app.session.tool_typed_text(&m, app.view_info()).is_err() {
        // The marked text is already in the document, so clearing the mark keeps it.
        app.session.set_tool_option("unmark", &json!(true));
    }
}

/// What the part did this pass; it reports no value because the engine tool owns the text.
#[derive(Debug)]
pub(crate) struct TypeEditorOutput {
    response: Response,
    /// The part appeared this pass without the keys.
    unfocused_start: bool,
}

impl Outcome for TypeEditorOutput {
    type Value = NoValue;

    fn response(&self) -> &Response {
        &self.response
    }
}

/// The part draws nothing: the tool's overlay draws the caret, selection and marked text.
#[derive(Clone, Debug, PartialEq, ComponentStyle)]
pub(crate) struct TypeEditorStyle {
    #[style(metrics)]
    metrics: Metrics,
}

/// The editor part over the engine Type tool's caret rectangle (screen space).
#[derive(craft::ui::contract::Component, craft::ui::contract::Props)]
pub(crate) struct TypeEditor<'a> {
    #[common]
    common: Common,
    app: &'a mut VectorcraftApp,
    caret: Rect,
    /// The window's context, which the app commands run in.
    ctx: egui::Context,
}

fn interrupt_marked_text(app: &mut VectorcraftApp, interrupt_ime: impl FnOnce()) {
    app.ime_marked = None;
    app.session.set_tool_option("unmark", &json!(true));
    interrupt_ime();
}

impl<'a> TypeEditor<'a> {
    /// A part for the tool's caret at `caret`, the instance of [`TypeEditorCommand`]'s scope while it has the keys.
    fn new(app: &'a mut VectorcraftApp, caret: Rect, ctx: egui::Context) -> Self {
        TypeEditor { common: Common::new(), app, caret, ctx }.label(tl!("Type")).command_scope(TYPE_EDITOR_SCOPE)
    }

    /// Applies a frame's inputs and commands in the order they came. After a refused surrounding deletion, or a refused
    /// preedit that ended a composition, the text queued with the next IME commit is dropped, unless a later preedit in
    /// the frame started a composition that the commit ends. After a Paste that opens a question, nothing more of the
    /// frame is applied: the question has the keys.
    fn apply_steps(&mut self, steps: Vec<EditorStep<TypeEditorCommand>>, view: ViewInfo, pasted: Option<String>, mut interrupt_ime: impl FnMut()) {
        // Inputs and commands in the order they came: once a command (Cmd+Enter) ended the edit, the frame's later
        // typing is not the edit's, as production read the frame's keys in order.
        let mut steps = steps.into_iter().peekable();
        let mut drop_commit_text = false;
        while let Some(step) = steps.next() {
            match step {
                EditorStep::Input(input) if self.app.session.tool_wants_text() => {
                    // The IME queues a commit marker immediately before its replacement text. With nothing marked, the
                    // tool would type that text beside the text the refusal left.
                    if matches!(input, EditorInput::ImeCommit)
                        && std::mem::take(&mut drop_commit_text)
                        && !self.app.session.tool_composing()
                        && matches!(steps.peek(), Some(EditorStep::Input(EditorInput::Text(_))))
                    {
                        let _ = steps.next();
                    }
                    let paste = matches!(input, EditorInput::Edit(EditCommand::Paste));
                    drop_commit_text |= self.apply(input, view, pasted.clone(), &mut interrupt_ime);
                    if paste && self.app.modal_pending() {
                        break;
                    }
                }
                EditorStep::Command(command, mut fired) => match command.app_command() {
                    Some(id) => {
                        fired.command = crate::keymap::command_of(id);
                        crate::shortcuts::run_fired(self.app, &self.ctx, &fired);
                    }
                    None => match command.step_key() {
                        // The chord's Shift and command modifier go with it: the tool reads which attribute and how far.
                        Some(key) if self.app.session.tool_wants_text() => {
                            text_key(self.app, key, Mods { alt: true, shift: fired.mods.shift, cmd: fired.mods.cmd, ..Mods::default() });
                        }
                        Some(_) => {}
                        None => self.run(command, view),
                    },
                },
                _ => {}
            }
        }
    }

    /// Applies one input of the editor part to the engine tool; a Paste types `pasted`, the text the paste delivered,
    /// or else the clipboard's. Returns true to drop queued IME commit text after a refused surrounding deletion
    /// or a refused preedit that ended a composition.
    fn apply(&mut self, input: EditorInput, view: ViewInfo, pasted: Option<String>, interrupt_ime: impl FnOnce()) -> bool {
        let app = &mut *self.app;
        match input {
            EditorInput::Text(text) => {
                let r = app.session.tool_typed_text(&text, view);
                crate::canvas::apply_requests(app, r);
            }
            EditorInput::Preedit { text, cursor, .. } => {
                // The IME's cursor counts bytes of `text`; the tool counts characters.
                let chars = |at: usize| text.get(..at).map_or_else(|| text.chars().count(), |head| head.chars().count());
                let active = cursor.map(|r| chars(r.start)..chars(r.end));
                let was_composing = app.session.tool_composing();
                let r = app.session.tool_preedit(&text, active, view);
                let drop_commit_text = r.is_err() && was_composing;
                if r.is_err() {
                    interrupt_marked_text(app, interrupt_ime);
                } else {
                    app.ime_marked = Some(text.to_string()).filter(|t| !t.is_empty());
                }
                crate::canvas::apply_requests(app, r);
                return drop_commit_text;
            }
            EditorInput::ImeCommit => app.ime_marked = None,
            // The window lost the focus, and no commit follows.
            EditorInput::EndComposition => keep_marked_text(app),
            EditorInput::DeleteSurrounding { before, after, unit, .. } => {
                let unit = match unit {
                    ImeUnit::Bytes => SurroundingUnit::Bytes,
                    _ => SurroundingUnit::Chars,
                };
                let r = app.session.tool_ime_delete_surrounding(before, after, unit, view);
                let refused = r.is_err();
                if refused {
                    interrupt_marked_text(app, interrupt_ime);
                }
                crate::canvas::apply_requests(app, r);
                return refused;
            }
            EditorInput::Move(step, mods) => {
                if let Some((key, mods)) = move_key(step, mods) {
                    text_key(app, key, mods);
                }
            }
            EditorInput::Delete { forward, by, .. } => {
                let key = if forward { ToolKey::Delete } else { ToolKey::Backspace };
                text_key(app, key, Mods { cmd: !matches!(by, Granularity::Unit), ..Mods::default() });
            }
            EditorInput::Newline { shift, .. } => text_key(app, ToolKey::Enter, Mods { shift, ..Mods::default() }),
            EditorInput::Tab => text_key(app, ToolKey::Tab, Mods::default()),
            // The framework routes Escape to the focused part.
            EditorInput::Cancel => end_edit(app, ToolKey::Escape, Mods::default(), view),
            EditorInput::Edit(command) => match command {
                EditCommand::Copy => {
                    text_copy(app, false);
                }
                EditCommand::Cut => drop(copy_or_cut_text(app, true)),
                // The status bar already shows why a paste failed.
                EditCommand::Paste => drop(text_paste(app, pasted, false)),
                EditCommand::SelectAll => {
                    if let Err(e) = app.run("select.all", json!({})) {
                        app.status(e);
                    }
                }
                EditCommand::Delete => text_key(app, ToolKey::Delete, Mods::default()),
                // `EditorState::can_undo` stays false: undo and redo fall through to the app's commands.
                _ => {}
            },
            // The press that selects is the tool's (the canvas hosts it).
            _ => {}
        }
        false
    }

    /// Runs one command of [`TypeEditorCommand`].
    fn run(&mut self, command: TypeEditorCommand, view: ViewInfo) {
        let app = &mut *self.app;
        if let Some((c, _)) = command.character() {
            let r = app.session.tool_typed_text(&c.to_string(), view);
            crate::canvas::apply_requests(app, r);
            return;
        }
        match command {
            TypeEditorCommand::Commit => end_edit(app, ToolKey::Enter, Mods { cmd: true, ..Mods::default() }, view),
            TypeEditorCommand::Bold | TypeEditorCommand::Italic => {
                let face = if command == TypeEditorCommand::Bold { Face::Bold } else { Face::Italic };
                if let Err(e) = toggle_face(app, face) {
                    app.status(e);
                }
            }
            _ => {}
        }
    }
}

/// Escape or Cmd+Enter, which end the edit: the tool's requests run, so it goes back to the tool used before.
fn end_edit(app: &mut VectorcraftApp, key: ToolKey, mods: Mods, view: ViewInfo) {
    let r = app.session.tool_key(key, mods, view);
    crate::canvas::apply_requests(app, r);
}

/// The tool key and modifiers the engine's key handler reads for a logical move: the command modifier is the tool's
/// word, paragraph and document reach, Shift extends. Page moves have no tool key.
fn move_key(step: NavMove, mods: MoveMods) -> Option<(ToolKey, Mods)> {
    let key = match step {
        NavMove::Back => ToolKey::Left,
        NavMove::Forward => ToolKey::Right,
        NavMove::Up => ToolKey::Up,
        NavMove::Down => ToolKey::Down,
        NavMove::Start => ToolKey::Home,
        NavMove::End => ToolKey::End,
        _ => return None,
    };
    let wide = !matches!(mods.by, Granularity::Unit | Granularity::Line);
    Some((key, Mods { shift: mods.extend, cmd: wide, ..Mods::default() }))
}

impl Component for TypeEditor<'_> {
    const ROLE: Role = Role::MULTILINE_TEXT_INPUT;
    const INPUT: craft::ui::contract::Input = craft::ui::contract::Input::Editor;
    // The app's Cmd chords and function keys run while the Type tool types, as in production.
    const KEYS: KeyUse = KeyUse::CODE.with_command_keys();
    type Style = TypeEditorStyle;
    type Output = TypeEditorOutput;

    fn style(_: &StyleCx<'_>, _: TypeEditorStyleKey) -> TypeEditorStyle {
        TypeEditorStyle { metrics: Metrics::new() }
    }

    fn sense(&self) -> Sense {
        Sense::FOCUS | Sense::TAKE_FOCUS
    }

    fn measure(&mut self, _cx: &MeasureCx<'_, Self>) -> Vec2 {
        self.caret.size()
    }

    fn parts(&mut self, rect: Rect, cx: &mut PartsCx<'_, Self>) {
        cx.editor(EDITOR, rect, EditorPurpose::Text);
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        let steps = cx.editor_steps::<TypeEditorCommand>();
        let pasted = match cx.clipboard().paste() {
            Pending::Ready(content) => content.text.as_deref().map(str::to_owned),
            _ => None,
        };
        let mut fired = Vec::new();
        // Windows' Alt-code entry takes every Alt+digit no focused component claims, top-row digits too; production
        // read codes from the keypad only, so the character commands claim their Alt+digit chords and run them here.
        let digit_chords: Vec<(craft::keymap::Chord, TypeEditorCommand)> = TypeEditorCommand::defs()
            .unwrap_or_default()
            .iter()
            .filter_map(|def| {
                let command = TypeEditorCommand::from_ref(&def.command).filter(|c| c.character().is_some())?;
                let chord = cx.resolve_command(def.command.clone())?.chord?;
                (chord.mods == craft::keymap::Mods::ALT && chord.key.is_digit()).then_some((chord, command))
            })
            .collect();
        let chords: Vec<_> = digit_chords.iter().map(|(chord, _)| *chord).collect();
        for &chord in &chords {
            cx.claim(chord);
        }
        while let Some(chord) = cx.take_first_claimed(&chords) {
            fired.extend(digit_chords.iter().find(|(c, _)| *c == chord).map(|(_, command)| *command));
        }
        // A new edit takes the keys ([`show`]); a click away loses them.
        if !cx.appeared() && !cx.is_focused() {
            keep_marked_text(self.app);
        }
        let view = self.app.view_info();
        self.apply_steps(steps, view, pasted, || cx.ime_interrupt());
        for command in fired {
            // A question that a Paste of the frame opened has the keys.
            if self.app.session.tool_wants_text() && !self.app.modal_pending() {
                self.run(command, view);
            }
        }
    }

    fn paint(&mut self, _ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let mut state = EditorState::new(self.caret, &[], TextPos::default());
        state.composing = self.app.session.tool_composing();
        cx.editor_state(state);
    }

    fn finish(self, cx: Cx<'_, Self>) -> TypeEditorOutput {
        TypeEditorOutput { response: cx.response.clone(), unfocused_start: cx.appeared() && !cx.is_focused() }
    }
}

/// Shows the editor part over the Type tool's caret while the tool edits text, before the tool host; returns the part's
/// id. A new edit target is a new IME owner, so a reloaded document interrupts its composition. The part is shown at
/// the caret's rect and takes no room in the canvas's flow, as the canvas's other overlays are.
///
/// The keys of a pass go to what had the focus as it began. An edit that a script's run left starts without a press, so
/// the text typed in its first pass is typed here when the canvas `canvas` had the keys ([`type_first_text`]).
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui, canvas: Option<egui::Id>) -> Option<egui::Id> {
    if !app.session.tool_wants_text() || app.viewport_hidden(ui.ctx()) {
        return None;
    }
    let view = app.view_info();
    let (a, b) = app.session.tool_ime_caret(view)?;
    let target = app.session.tool_ime_target(view)?;
    let canvas_view = app.canvas_view()?;
    // At a quarter turn, and in vertical type, the caret is horizontal. Its editor still needs positive area to take focus.
    let caret = Rect::from_two_pos(canvas_view.to_screen(a), canvas_view.to_screen(b)).expand(1.0);
    let out = TypeEditor::new(app, caret, ui.ctx().clone()).id_salt(target).show_at(ui, caret);
    // Typing goes to the edit that starts, as a click on the part would take the keys.
    if out.unfocused_start {
        let left = app.session.script_left_text() && !app.dialog_has_keys() && canvas.is_some_and(|id| crate::canvas::canvas_has_keys(app, id));
        if focus::request(ui.ctx(), FocusTarget::Id(out.response.id)) && left {
            type_first_text(app, ui.ctx(), view);
        }
    }
    Some(out.response.id)
}

/// Types the text of the pass's events in the edited text, and deletes there with Backspace and Delete, in the order they
/// came. The keys that type run no command ([`crate::caches::CanvasCache::typed_first_text`]).
fn type_first_text(app: &mut VectorcraftApp, ctx: &egui::Context, view: ViewInfo) {
    use egui::Event;
    for event in ctx.input(|i| i.events.clone()) {
        match event {
            Event::Text(text) => {
                app.canvas.typed_first_text.get_or_insert_with(|| crate::shortcuts::RightAlt::in_pass(ctx));
                let r = app.session.tool_typed_text(&text, view);
                crate::canvas::apply_requests(app, r);
            }
            Event::Key { key: key @ (egui::Key::Backspace | egui::Key::Delete), pressed: true, modifiers, .. } if modifiers.is_none() => {
                app.canvas.typed_first_text.get_or_insert_with(|| crate::shortcuts::RightAlt::in_pass(ctx));
                text_key(app, if key == egui::Key::Delete { ToolKey::Delete } else { ToolKey::Backspace }, Mods::default());
            }
            _ => {}
        }
    }
}

/// What [`keep_keys`] keeps between passes of the keys' way out of the edit.
#[derive(Default)]
pub(crate) struct KeysAway {
    /// A pointer press set the focus and keyboard navigation has yet to move it. A popup, menu or dialog preserves
    /// how its opener got the focus.
    by_pointer: bool,
    /// What had the focus in the last pass, and whether a pointer button was pressed in it.
    last: (Option<egui::Id>, bool),
    /// A popup, a menu or a dialog was open in the last pass.
    layer: bool,
    /// A panel was open in an icon column's flyout in the last pass.
    flyout: bool,
}

/// Called in every pass that showed `editor`, the edit's part, after the tool host on `canvas`: while the edit goes on
/// and nothing else has a use for the keys, they are the edit's, so a letter typed in it chooses no tool.
///
/// A press on the document canvas focuses the canvas. A press of the Type tool in type gives the keys back at once, so
/// keys that arrive before its release is read are typed. During a press that its release may end in new type, and during
/// a press of a lent tool (Cmd+Space's zoom marquee), the keys go back when the press ends. A press on a control that
/// types nothing (an alignment button) leaves the focus nowhere, and a popup, menu or dialog that closes leaves it on
/// the canvas or on the control that opened it: the keys go back once the button is up. A text field keeps them, and so
/// does what Tab or F6 reached, a control or the canvas itself.
pub(crate) fn keep_keys(app: &mut VectorcraftApp, ctx: &egui::Context, canvas: egui::Id, editor: egui::Id, press: PressPhase) {
    let (pressed, up) = ctx.input(|i| (i.pointer.any_pressed(), !i.pointer.any_down()));
    let focused = ctx.memory(|m| m.focused());
    let layer = app.dialog_has_keys();
    // A popup open over a flyout hides it here, so the flyout counts as it was until the popup closes.
    let flyout = if layer { app.canvas.type_keys_away.flyout } else { app.any_dialog_open() };
    let came_with_open = focus::focus_came_with_open(ctx);
    let away = &mut app.canvas.type_keys_away;
    let had_layer = std::mem::replace(&mut away.layer, layer);
    let had_flyout = std::mem::replace(&mut away.flyout, flyout);
    let closed = !layer && (had_layer || had_flyout && !flyout);
    let (last, last_pressed) = std::mem::replace(&mut away.last, (focused, pressed));
    // A press moves the focus as its pass ends, so in the next pass only a move since that end is a key's.
    let moved = if last_pressed { focused.and_then(|id| ctx.read_response(id)).is_some_and(|r| r.gained_focus()) } else { focused != last };
    let by_key = moved && !pressed && !layer && !closed && !came_with_open;
    // The overlay stack still has the popup's rect in the pass that dismisses it.
    let outside_popup = pressed
        && layer
        && overlay::top(ctx).and_then(|id| overlay::entry(ctx, id)).is_some_and(|entry| {
            entry.rank == overlay::Rank::Popup
                && ctx.input(|i| {
                    i.events.iter().any(|event| matches!(event, egui::Event::PointerButton { pos, pressed: true, .. } if !entry.rect.contains(*pos)))
                })
        });
    away.by_pointer = pressed && (!layer || outside_popup) || away.by_pointer && !by_key;
    // No key chose the focus, so the canvas gives it back.
    let unchosen = focused.is_none() || away.by_pointer;
    // The focus a popup left on its opener, or a panel's flyout took for its first control, as the pointer opened it.
    let given = away.by_pointer && (closed || flyout && came_with_open);
    if !app.session.tool_wants_text() {
        return;
    }
    let back = match press {
        PressPhase::Release { .. } | PressPhase::Cancel { .. } => true,
        PressPhase::Down { .. }
            if !crate::canvas::view_tool_held(app)
                && crate::canvas::shown_tool(app, ctx) == app.session.tool_id()
                && !app.session.tool_edits_on_release() =>
        {
            // The press ends a composition, as losing the keys does.
            keep_marked_text(app);
            true
        }
        _ => up && !layer && (unchosen && crate::canvas::canvas_has_keys(app, canvas) || given && !WindowHost::of(ctx).typing()),
    };
    if back {
        focus::request(ctx, FocusTarget::Id(editor));
    }
}

/// Applies `inputs`, which came in one frame, to the type being edited.
#[cfg(test)]
pub(crate) fn apply_inputs(app: &mut VectorcraftApp, inputs: impl IntoIterator<Item = EditorInput>) {
    let view = app.view_info();
    let mut editor = TypeEditor::new(app, Rect::NOTHING, egui::Context::default());
    editor.apply_steps(inputs.into_iter().map(EditorStep::Input).collect(), view, None, || {});
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_engine::Session;

    #[test]
    fn refused_ime_surrounding_deletion_clears_the_mark() {
        assert_ime_refused(3..4, EditorInput::delete_surrounding(0, 2), false);
    }

    #[test]
    fn refused_ime_surrounding_deletion_drops_the_queued_replacement() {
        assert_ime_refused(3..4, EditorInput::delete_surrounding(0, 2), true);
    }

    #[test]
    fn refused_ime_preedit_clears_the_mark() {
        assert_ime_refused(5..6, EditorInput::preedit("b", None), false);
    }

    /// The window losing the focus ends the composition even where the tool refuses to type the marked text again.
    #[test]
    fn refused_end_of_an_ime_composition_clears_the_mark() {
        let (mut app, _) = ime_dialog_preview();
        let view = app.view_info();
        app.session.set_tool_option("select", &json!({"start": 3, "end": 4}));
        let mut editor = TypeEditor::new(&mut app, Rect::NOTHING, egui::Context::default());
        editor.apply(EditorInput::preedit("a", None), view, None, || panic!("an accepted preedit interrupts nothing"));
        // Place the mark over text that flows into the next frame without the preview.
        editor.app.session.set_tool_option("markedRange", &json!({"start": 5, "end": 6}));
        assert!(editor.app.session.tool_composing());
        let shown = editor.app.session.doc().unwrap().doc.clone();
        editor.apply(EditorInput::EndComposition, view, None, || {});
        assert!(!editor.app.session.tool_composing());
        assert!(editor.app.ime_marked.is_none());
        assert_eq!(editor.app.session.doc().unwrap().doc, shown, "the marked text stays as typed");
    }

    #[test]
    fn refused_ime_preedit_drops_the_queued_commit_only_during_composition() {
        for composing in [true, false] {
            let (mut app, a) = ime_dialog_preview();
            let view = app.view_info();
            let mut editor = TypeEditor::new(&mut app, Rect::NOTHING, egui::Context::default());
            if composing {
                editor.app.session.set_tool_option("select", &json!({"start": 3, "end": 4}));
                editor.apply(EditorInput::preedit("a", None), view, None, || panic!("preedit fits in the editing frame"));
                // Place the mark over text that flows into the next frame without the preview.
                editor.app.session.set_tool_option("markedRange", &json!({"start": 5, "end": 6}));
            } else {
                editor.app.session.set_tool_option("select", &json!({"start": 6, "end": 6}));
            }
            assert_eq!(editor.app.session.tool_composing(), composing);
            let before = editor.app.session.doc().unwrap().doc.story_text(vectorcraft_doc::NodeId(a));
            let steps = [EditorInput::preedit("B", None), EditorInput::ImeCommit, EditorInput::Text("B".into())];
            let mut interrupted = false;
            editor.apply_steps(steps.into_iter().map(EditorStep::Input).collect(), view, None, || interrupted = true);
            assert!(interrupted);
            assert!(!editor.app.session.tool_composing());
            assert!(editor.app.ime_marked.is_none());
            editor.app.keep_typing().unwrap();
            let after = editor.app.session.doc().unwrap().doc.story_text(vectorcraft_doc::NodeId(a));
            let mut expected = before;
            if !composing {
                expected.insert(6, 'B');
            }
            assert_eq!(after, expected);
        }
    }

    /// A commit after a refused surrounding deletion replaces the marked text of a preedit that composes again in the
    /// same frame.
    #[test]
    fn ime_commit_after_a_resumed_composition_replaces_its_mark() {
        let (mut app, a) = ime_dialog_preview();
        let view = app.view_info();
        app.session.set_tool_option("select", &json!({"start": 3, "end": 4}));
        let mut editor = TypeEditor::new(&mut app, Rect::NOTHING, egui::Context::default());
        editor.apply(EditorInput::preedit("a", None), view, None, || panic!("an accepted preedit interrupts nothing"));
        let before = editor.app.session.doc().unwrap().doc.story_text(vectorcraft_doc::NodeId(a));
        let inputs = [EditorInput::delete_surrounding(0, 2), EditorInput::preedit("b", None), EditorInput::ImeCommit, EditorInput::Text("c".into())];
        editor.apply_steps(inputs.into_iter().map(EditorStep::Input).collect(), view, None, || {});
        assert!(!editor.app.session.tool_composing(), "the commit ends the composition the second preedit started");
        editor.app.keep_typing().unwrap();
        let after = editor.app.session.doc().unwrap().doc.story_text(vectorcraft_doc::NodeId(a));
        let mut expected = before;
        expected.insert(4, 'c');
        assert_eq!(after, expected);
    }

    fn ime_dialog_preview() -> (VectorcraftApp, u64) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
        let area = json!({"x": 10, "y": 10, "text": "Aaaa\nBbbb\nCccc", "size": 12, "area": {"width": 150, "height": 20}});
        let a = app.run("text.create", area).unwrap()["id"].as_u64().unwrap();
        let b = app.run("text.thread.add", json!({"from": a, "rect": [200, 10, 150, 200]})).unwrap()["id"].as_u64().unwrap();
        let view = app.view_info();
        app.session.select_tool("type", view).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 3, "caret": 3}));
        let mut preview = crate::dialogs::preview::LivePreview::default();
        preview.run(&mut app, true, "Format", "text.setFormat", &json!({"ids": [a, b], "autoLeading": 20})).unwrap().unwrap();
        (app, a)
    }

    fn assert_ime_refused(range: std::ops::Range<usize>, refused: EditorInput, queued_commit: bool) {
        let (mut app, a) = ime_dialog_preview();
        let view = app.view_info();
        app.session.set_tool_option("select", &json!({"start": range.start, "end": range.end}));
        let mut interrupted = false;
        let mut editor = TypeEditor::new(&mut app, Rect::NOTHING, egui::Context::default());
        if matches!(&refused, EditorInput::DeleteSurrounding { .. }) {
            editor.apply(EditorInput::preedit("a", None), view, None, || panic!("an accepted preedit interrupts nothing"));
            assert!(editor.app.session.tool_composing());
        } else {
            editor.app.ime_marked = Some("a".into());
        }
        assert!(editor.app.ime_marked.is_some());
        let shown = editor.app.session.doc().unwrap().doc.clone();
        let mut steps = vec![EditorStep::Input(refused)];
        if queued_commit {
            steps.extend([EditorStep::Input(EditorInput::ImeCommit), EditorStep::Input(EditorInput::Text("X".into()))]);
        }
        editor.apply_steps(steps, view, None, || interrupted = true);
        assert!(interrupted);
        assert_eq!(editor.app.ui.status, vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
        assert!(editor.app.ime_marked.is_none());
        assert!(!editor.app.session.tool_composing());
        assert_eq!(editor.app.session.doc().unwrap().doc, shown);

        if queued_commit {
            editor.app.session.set_tool_option("select", &json!({"start": range.start, "end": range.end}));
            let inputs = [
                EditorInput::preedit("a", None),
                EditorInput::delete_surrounding(0, 2),
                EditorInput::Text("Y".into()),
                EditorInput::ImeCommit,
                EditorInput::Text("X".into()),
                EditorInput::Text("Z".into()),
            ];
            editor.apply_steps(inputs.into_iter().map(EditorStep::Input).collect(), view, None, || {});
            editor.app.keep_typing().unwrap();
            let story = editor.app.session.doc().unwrap().doc.story_text(vectorcraft_doc::NodeId(a));
            assert!(story.contains("YZ"));
            assert!(!story.contains('X'));
        }
    }
}
