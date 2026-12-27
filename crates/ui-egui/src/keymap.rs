//! VectorCraft's keymap on [`craft_keymap`]: the catalogue of everything a shortcut can run, the
//! bridge between VectorCraft's chord spellings and the crate's, and the loader of the user's
//! saved shortcut sets.
//!
//! Entry keys are VectorCraft's everywhere outside this module: a command id, `tool:<id>`, or
//! `panel:<id>` for the Window menu item showing a panel (`window.panel {panel}`), `effect:<id>`
//! for an Effect menu item, or `plugin:<id>` for a filter plug-in's Object › Plug-ins item
//! (`plugin.dialog {id}`). An opacity preset or a menu item with params of its own, such as a
//! Type › Change Case item, is its command with its params (`type.changeCase {"case":"upper"}`), as
//! [`CommandRef::key`] writes it. So is a setting's row on the Preferences tab
//! (`ui.preferences.toggle {"key":"usePreciseCursors"}`) and on the While Held tab
//! (`ui.whileHeld {"command":"view.smartGuides"}`). Chord texts read by [`stored`] are VectorCraft's (`Cmd+Shift+]`,
//! `Comma`, `Period`, `~` for the backtick key, `=` for Plus with modifiers). Inside an [`Overrides`] keys and texts are the crate's.

use std::collections::HashSet;
use std::sync::{OnceLock, RwLock};

use craft::keymap::{Binding, Chord, CommandDef, CommandKind, CommandRef, Key, Mods, Overrides, Platform, Scope};
use craft::ui::runtime::commands::{self, ChromeCommand, CommandSet as _};
use serde_json::{Value, json};

use crate::shortcut_editor::{self, EffectItem, Entry, Snapshot};
use crate::shortcuts::switches;

/// Menu commands whose label flips between Show and Hide (see `menus::dynamic_label`).
pub const TOGGLES: &[&str] = &[
    "view.edges",
    "view.template",
    "view.cornerWidget",
    "view.shapeWidgets",
    "view.textThreads",
    "type.hiddenCharacters",
    "view.gradientAnnotator",
    "view.artboards",
    "view.rulers",
    "view.boundingBox",
    "view.transparencyGrid",
    "view.showMissingLinks",
    "view.guides",
    "view.grid",
    "view.slices.hide",
    "view.printTiling",
    "perspective.grid.show",
    "perspective.grid.rulers",
];

// ---------- entry keys ----------

/// The command an entry key runs.
pub fn command_of(key: &str) -> CommandRef {
    if key.starts_with("effect:") {
        return command_in(key, &shortcut_editor::effect_items());
    }
    command_in(key, &[])
}

/// The command an entry key runs while the Effect menu holds `effects`.
fn command_in(key: &str, effects: &[EffectItem]) -> CommandRef {
    if let Some(panel) = key.strip_prefix("panel:") {
        return CommandRef::with_params("window.panel", json!({ "panel": panel }));
    }
    // An Effect menu item (#3296): what its item runs, its dialog unless it has no options. An
    // effect the menu does not hold (a plug-in removed for now) is named by its dialog.
    if let Some(effect) = key.strip_prefix("effect:") {
        let command = effects.iter().find(|e| e.effect == effect).map_or("effect.dialog", |e| e.command);
        return CommandRef::with_params(command, json!({ "effect": effect }));
    }
    // A filter plug-in's Object › Plug-ins item, installed or not: what its item runs.
    if let Some(id) = key.strip_prefix("plugin:") {
        return CommandRef::with_params("plugin.dialog", json!({ "id": id }));
    }
    // Opacity entries use the parameterized engine command as their stored key, so each has its own binding.
    if key.starts_with("transparency.set ")
        && let Some(command) = CommandRef::parse_key(key)
        && let Some(percent) = command.params.get("opacity").and_then(Value::as_u64)
        && (10..=100).contains(&percent)
        && percent.is_multiple_of(10)
        && command.params.as_object().is_some_and(|params| params.len() == 1)
    {
        return command;
    }
    // The items of Type › Change Case run one command with a different `case`, so each is its own entry (#14628), and so
    // is every other menu item with params of its own and every setting of the Preferences and While Held tabs.
    if key.contains(' ')
        && let Some(command) = CommandRef::parse_key(key)
        && (shortcut_editor::has_item_row(&command.id, &command.params) || switches::has_row(&command))
    {
        return command;
    }
    // Tab's and Shift+Tab's panels toggles are the framework's chrome commands: only their chords toggle the panels
    // instead of moving focus.
    if let Some((_, chrome)) = CHROME.iter().find(|(entry, _)| *entry == key) {
        return (*chrome).into();
    }
    CommandRef::new(key)
}

/// The items of Type › Change Case: (label, the `case` its `type.changeCase` runs with).
pub(crate) const CHANGE_CASES: [(&str, &str); 4] =
    [("UPPERCASE", "upper"), ("lowercase", "lower"), ("Title Case", "title"), ("Sentence case", "sentence")];

/// The entry keys of Tab's Panels toggle (`window.dock`) and Shift+Tab's (`window.panels`), with the framework's
/// chrome command each runs.
const CHROME: [(&str, ChromeCommand); 2] = [("window.dock", ChromeCommand::TogglePanels), ("window.panels", ChromeCommand::TogglePanelsKeepTools)];

/// The entry key of the framework's chrome command `command`, when it is one of [`CHROME`].
fn chrome_entry(command: &CommandRef) -> Option<&'static str> {
    let chrome = ChromeCommand::from_ref(command)?;
    CHROME.iter().find(|(_, c)| *c == chrome).map(|(entry, _)| *entry)
}

/// The app command whose state the row of `command` shows: `window.dock` and `window.panels` for the framework's
/// panels toggles.
pub(crate) fn state_id(command: &CommandRef) -> &str {
    chrome_entry(command).unwrap_or(&command.id)
}

/// The entries of `overrides` that the keymap reads, each with its command: one per command, the plain key's, else the
/// first other spelling of it (`edit.undo {}`).
pub(crate) fn read_entries(overrides: &Overrides) -> impl Iterator<Item = (CommandRef, &[String])> {
    let mut seen = HashSet::new();
    overrides.iter().filter_map(move |(key, texts)| {
        let command = CommandRef::parse_key(key)?;
        let plain = command.key();
        let read = key == plain || (overrides.get(&plain).is_none() && !seen.contains(&plain));
        seen.insert(plain);
        read.then_some((command, texts))
    })
}

/// The bindings that the keymap on platform `p` takes from `texts`, an entry's in a set. It keeps a command's defaults
/// when its entry has texts and none of them is one.
pub(crate) fn usable_bindings(texts: &[String], p: Platform) -> impl Iterator<Item = Binding> {
    let reserved = craft::keymap::reserved::system(p);
    let is_reserved = move |chord: Chord| reserved.iter().any(|r| r.effective(p) == chord.effective(p));
    let parsed = texts.iter().filter_map(|text| Binding::parse(text).ok());
    parsed
        .filter(move |b| in_known_scope(b) && b.trigger.chord().is_none_or(|chord| !is_reserved(chord) && (!b.trigger.is_hold() || holdable(chord))))
}

/// Whether the keymap takes a hold of `chord`: a letter, digit or symbol key other than the backtick, without Cmd or Ctrl.
fn holdable(Chord { mods, key }: Chord) -> bool {
    (key.is_letter() || key.is_digit() || key.is_symbol()) && key != Key::Backtick && !(mods.cmd || mods.ctrl)
}

/// Whether the keymap knows the scope of `binding`, which is no scope, the application's or that of a linked command set.
/// The keymap drops a binding in any other scope (`No Such Panel: Alt+K`).
fn in_known_scope(binding: &Binding) -> bool {
    static LINKED: OnceLock<HashSet<Scope>> = OnceLock::new();
    let linked = || commands::sets().into_iter().filter_map(|set| (set.defs)().ok()).flatten().map(|def| def.scope).collect();
    binding.scope.as_ref().is_none_or(|scope| scope.is_app() || LINKED.get_or_init(linked).contains(scope))
}

/// `overrides` as the window's keymap takes them. Each Effect menu item's shortcut is under the
/// command its item runs while the menu holds `effects`: a shortcut saved while a plug-in effect was
/// missing, or while it had options it no longer has, stays that effect's. The Type tool's copies of
/// app commands have no entry of their own ([`shortcut_editor::move_type_copies`]).
pub(crate) fn overrides_in_use(overrides: &Overrides, effects: &[EffectItem]) -> Overrides {
    let mut out = overrides.clone();
    shortcut_editor::move_type_copies(&mut out, platform());
    for (k, texts) in overrides.iter() {
        let entry = entry_of_stored(k);
        if !entry.starts_with("effect:") {
            continue;
        }
        let now = command_in(&entry, effects).key();
        if now != k && out.get(&now).is_none() {
            out.remove(k);
            let _ = out.insert(now, texts.to_vec());
        }
    }
    out
}

/// The entry key of a command: `panel:<id>` for `window.panel {panel}`, `effect:<id>` for an
/// Effect menu item and `plugin:<id>` for `plugin.dialog {id}`.
pub fn entry_key(command: &CommandRef) -> String {
    match (command.id.as_str(), command.params.get("panel").and_then(Value::as_str)) {
        ("window.panel", Some(panel)) => format!("panel:{panel}"),
        ("effect.dialog" | "effect.apply", _) if command.params.get("effect").and_then(Value::as_str).is_some() => {
            format!("effect:{}", command.params.get("effect").and_then(Value::as_str).unwrap_or_default())
        }
        ("plugin.dialog", _) if command.params.get("id").and_then(Value::as_str).is_some() => {
            format!("plugin:{}", command.params.get("id").and_then(Value::as_str).unwrap_or_default())
        }
        _ if let Some(entry) = chrome_entry(command) => entry.to_string(),
        _ => command.key(),
    }
}

/// The [`Overrides`] key of an entry key.
pub fn stored_key(key: &str) -> String {
    if key.starts_with("panel:") || key.starts_with("effect:") || key.starts_with("plugin:") || CHROME.iter().any(|(entry, _)| *entry == key) {
        command_of(key).key()
    } else {
        key.to_string()
    }
}

/// The entry key of an [`Overrides`] key.
pub fn entry_of_stored(key: &str) -> String {
    CommandRef::parse_key(key)
        .filter(|c| {
            matches!(c.id.as_str(), "window.panel" | "effect.dialog" | "effect.apply" | "plugin.dialog") || ChromeCommand::from_ref(c).is_some()
        })
        .map_or_else(|| key.to_string(), |c| entry_key(&c))
}

// ---------- chord texts ----------

/// Plus alone is Plus; with modifiers the key is Equals (`+` is Shift+`=` on many layouts, so a
/// `Cmd+=` chord answers `+` however it is typed). Every reader of a chord's key goes through it.
fn plus_rule(mods: Mods, key: Key) -> Key {
    match key {
        Key::Plus | Key::Equals if mods.is_none() => Key::Plus,
        Key::Plus | Key::Equals => Key::Equals,
        k => k,
    }
}

/// The chord a key press with `modifiers` makes on `platform`; `None` for a key the crate does
/// not name.
pub fn chord_of_press(key: egui::Key, modifiers: egui::Modifiers, platform: Platform) -> Option<Chord> {
    let key = Key::from_egui(key)?;
    let mods = Mods::from_egui(&modifiers, platform);
    Some(Chord::new(mods, plus_rule(mods, key)))
}

/// A VectorCraft chord text as the menus show it on this platform; text that is no chord is
/// shown as written.
pub(crate) fn chord_text(s: &str) -> String {
    stored::parse_vc(s).map_or_else(|| s.to_string(), |c| c.display(platform()))
}

// ---------- catalogue ----------

/// A default shortcut of the catalogue.
fn vc_binding(text: &str) -> Option<Binding> {
    stored::parse_vc(text).map(Binding::new)
}

/// The default bindings of an entry on `p`: its default text, then the aliases the registry
/// spec does not carry, without repeats.
fn defaults_of(key: &str, p: Platform) -> Vec<Binding> {
    let mut texts: Vec<&str> = shortcut_editor::default_on(key, p).into_iter().collect();
    texts.extend(default_aliases(key, p).iter().copied());
    let mut out: Vec<Binding> = vec![];
    for b in texts.into_iter().filter_map(vc_binding) {
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// Returns canvas paste bindings from the active keymap, or the defaults before the keymap is built.
pub fn paste_bindings(keymap: Option<&craft::keymap::Keymap>, platform: Platform) -> Vec<Binding> {
    if let Some(keymap) = keymap {
        keymap.catalog().iter().filter(|def| def.command.id.starts_with("edit.paste")).flat_map(|def| keymap.bindings(&def.command)).collect()
    } else {
        vectorcraft_engine::command_specs()
            .iter()
            .filter(|spec| spec.id.starts_with("edit.paste"))
            .flat_map(|spec| defaults_of(spec.id, platform))
            .collect()
    }
}

/// Every listed entry as the crate sees it, in dispatch priority: commands (engine, then UI),
/// panels, tools. Each tool is its own group: tools never cycle.
pub(crate) fn catalog_defs(platform: Platform, snapshot: &Snapshot) -> Vec<CommandDef> {
    let rank = |e: &Entry| {
        if e.is_tool {
            2
        } else if e.key.starts_with("panel:") {
            1
        } else {
            0
        }
    };
    let mut entries: Vec<&Entry> = snapshot.entries.iter().collect();
    entries.sort_by_key(|e| rank(e));
    entries
        .into_iter()
        .map(|e| {
            let mut path: Vec<String> = e.group.split(" › ").filter(|s| !s.is_empty()).map(str::to_string).collect();
            let label = shortcut_editor::composed_label(&e.key).unwrap_or_else(|| e.label.clone());
            path.push(label.clone());
            let mut def = CommandDef::new(command_in(&e.key, &snapshot.effects), label, Scope::app()).with_path(path);
            if let Some(tool) = e.key.strip_prefix("tool:") {
                def = def.with_kind(CommandKind::Tool { group: Some(tool.to_string()) });
            }
            // The release of the key fires too, and it puts the setting back.
            if def.command.id == switches::WHILE_HELD {
                def = def.with_kind(CommandKind::Momentary);
            }
            if TOGGLES.contains(&e.key.as_str()) {
                def = def.toggle();
            }
            defaults_of(&e.key, platform).into_iter().fold(def, CommandDef::with_default)
        })
        .collect()
}

/// Additional defaults for commands whose primary shortcut remains in their command spec.
fn default_aliases(key: &str, p: Platform) -> &'static [&'static str] {
    match key {
        "edit.cut" if !p.is_mac() => &["F2"],
        "edit.copy" if !p.is_mac() => &["F3"],
        "edit.paste" if !p.is_mac() => &["F4"],
        "paint.lastColor" => &["Shift+,"],
        "paint.lastGradient" => &["Shift+."],
        "edit.clear" => &["Backspace"],
        // Superscript has the same default: the keymap runs Superscript while type is selected and Zoom In otherwise.
        "view.zoomIn" => &["Cmd+Shift+="],
        _ => &[],
    }
}

/// Cut, Copy and Paste with their primary shortcut and the function key [`default_aliases`] adds
/// outside macOS.
pub(crate) const EDIT_FUNCTION_KEYS: [(&str, &str, &str); 3] =
    [("edit.cut", "Cmd+X", "F2"), ("edit.copy", "Cmd+C", "F3"), ("edit.paste", "Cmd+V", "F4")];

/// On the web, the browser's operating system once egui reports it ([`note_os`]).
static WEB_PLATFORM: RwLock<Option<Platform>> = RwLock::new(None);

/// The platform shortcuts follow: the build's, and on the web the browser's operating system, so
/// Cmd shortcuts work in a browser on a Mac and Windows' reserved chords stay free on Windows.
pub fn platform() -> Platform {
    let web = if cfg!(target_arch = "wasm32") { WEB_PLATFORM.read().ok().and_then(|p| *p) } else { None };
    web.unwrap_or_else(Platform::current)
}

/// Records the operating system egui reports, which the web build reads from the browser.
pub fn note_os(ctx: &egui::Context) {
    if cfg!(target_arch = "wasm32") {
        let p = craft::keymap::egui::platform(ctx);
        if let Ok(mut web) = WEB_PLATFORM.write()
            && *web != Some(p)
        {
            *web = Some(p);
        }
    }
}

/// The loader of saved shortcut sets. [`profiles`] is the form this version writes; [`legacy`]
/// reads the three keys earlier versions wrote (`shortcut_overrides`, `shortcut_set`,
/// `shortcut_holds`), in VectorCraft's own spelling. Loading never fails: what cannot be used is
/// dropped or kept for `Keymap::problems`, and only an entry's first text is kept.
pub(crate) mod stored {
    use craft::keymap::{Binding, Chord, CommandRef, Key, Mods, Overrides, Platform, Profiles, Scope};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::{Map, Value};

    use super::{EDIT_FUNCTION_KEYS, entry_of_stored, plus_rule, stored_key, vc_binding};
    use crate::shortcut_editor;

    /// Serde `with` module of the saved [`Profiles`]: the crate's own form.
    pub(crate) mod profiles {
        use super::{Deserialize, Deserializer, Profiles, Serialize, Serializer};

        /// Writes the sets.
        pub(crate) fn serialize<S: Serializer>(profiles: &Profiles, s: S) -> Result<S::Ok, S::Error> {
            profiles.serialize(s)
        }

        /// Reads the sets. Zoom In's primary shortcut is pinned when a set is used
        /// ([`crate::shortcut_editor::use_active_set`]), with the keymap's own command scopes.
        pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Profiles, D::Error> {
            Profiles::deserialize(d)
        }
    }

    /// The sets that the three keys of earlier versions hold: the overrides on top of the set in
    /// use become a user set, through the crate's own name and size checks.
    pub(crate) fn legacy(overrides: &Value, set: Option<&str>, holds: &Value) -> Profiles {
        legacy_on(overrides, set, holds, super::platform())
    }

    /// [`legacy`] on platform `p`.
    pub(super) fn legacy_on(overrides: &Value, set: Option<&str>, holds: &Value, p: Platform) -> Profiles {
        let mut ov = from_value(overrides.clone());
        // Mouse buttons go before the edit primaries are pinned, so an entry they leave empty gets its defaults there.
        shortcut_editor::drop_clicks(&mut ov, p);
        // A hold on Zoom In expands its defaults without the shifted alias, which this old set never had.
        add_holds(&mut ov, holds);
        pin_edit_primaries(&mut ov, p);
        let mut profiles = Profiles::default();
        if let Some(name) = set {
            // A name no built-in set has (a custom one) leaves the default set in use.
            let _ = profiles.select(shortcut_editor::set_name(name), &shortcut_editor::BUILTINS);
        }
        if !ov.is_empty() {
            // Refused only over the crate's limits, which drop the entries that exceed them.
            let _ = profiles.store(ov, &shortcut_editor::BUILTINS, shortcut_editor::CUSTOM);
        }
        profiles
    }

    /// Adds each old hold shortcut (`"P"` under an entry) to that entry's list as `Hold P`. An
    /// entry with no override keeps its default shortcuts beside the hold.
    pub(crate) fn add_holds(overrides: &mut Overrides, holds: &Value) {
        let Some(holds) = holds.as_object() else { return };
        for (entry, text) in holds {
            let Some(text) = text.as_str() else { continue };
            let key = stored_key(entry);
            let mut texts: Vec<String> = match overrides.get(&key) {
                Some(t) => t.to_vec(),
                None => {
                    // A set from before Zoom In gained Cmd+Shift+= expands its old defaults: the alias is not the
                    // hold's to take.
                    let p = super::platform();
                    let shifted = vc_binding("Cmd+Shift+=").map(|b| b.trigger.effective(p));
                    super::defaults_of(entry, p)
                        .into_iter()
                        .filter(|b| entry != "view.zoomIn" || Some(b.trigger.effective(p)) != shifted)
                        .map(|b| b.to_string())
                        .collect()
                }
            };
            texts.push(format!("Hold {}", parse_vc(text).map_or_else(|| text.to_string(), |c| c.to_string())));
            // Refused only over the crate's limits.
            let _ = overrides.insert(key, texts);
        }
    }

    /// When a saved override assigns F2, F3 or F4 elsewhere without changing its edit command,
    /// keep only that edit command's primary shortcut so the saved assignment runs.
    fn pin_edit_primaries(overrides: &mut Overrides, p: Platform) {
        if p.is_mac() {
            return;
        }
        for (key, primary, alias) in EDIT_FUNCTION_KEYS {
            if overrides.get(key).is_some() {
                continue;
            }
            let Some(binding) = vc_binding(alias) else { continue };
            let assigned_elsewhere = overrides.iter().any(|(other, texts)| {
                other != key
                    && shortcut_editor::entry(&entry_of_stored(other)).is_some()
                    && texts.iter().any(|text| Binding::parse(text).is_ok_and(|b| b == binding))
            });
            if assigned_elsewhere {
                let _ = overrides.insert(key, vec![vc_to_crate(primary)]);
            }
        }
    }

    /// What [`pin_zoom_primary`] or [`pin_shared_points`] did.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum DefaultPin {
        /// The command already had an entry, or no other command took its newer default.
        Nothing,
        /// The command's entry without that default was added.
        Added,
        /// The set is full: the entry could not be added.
        Full,
    }

    /// Whether `key` names command `id`: `view.zoomIn {}` is the same command as `view.zoomIn` to the keymap.
    fn same_command(key: &str, id: &str) -> bool {
        CommandRef::parse_key(key).is_some_and(|command| command.key() == id)
    }

    /// A set saved before Zoom In gained Cmd+Shift+= may give that chord to Fit All and leave Zoom In on its
    /// defaults. Pin Zoom In to Cmd+= so the saved assignment keeps the shifted chord. Superscript's own default is
    /// not a reassignment: it shares the chord by design. `p` and `is_app` are those of [`pin_default`].
    pub(crate) fn pin_zoom_primary(overrides: &mut Overrides, p: Platform, is_app: &dyn Fn(&str) -> bool) -> DefaultPin {
        pin_default(overrides, "view.zoomIn", "Cmd+Shift+=", vec![vc_to_crate("Cmd+=")], Some("type.superscript"), p, is_app)
    }

    /// A set saved before the Shared Points tool had Shift+A may give that key to another command. Leave the tool
    /// without a shortcut there, so the saved assignment keeps the key. `p` and `is_app` are those of [`pin_default`].
    pub(crate) fn pin_shared_points(overrides: &mut Overrides, p: Platform, is_app: &dyn Fn(&str) -> bool) -> DefaultPin {
        pin_default(overrides, &format!("tool:{}", vectorcraft_tools::shared::ID), "Shift+A", vec![], None, p, is_app)
    }

    /// After an edit of a set: where `edited` gives Zoom In's or the Shared Points tool's newer default to another
    /// command too, writes that command's defaults as an entry of its own, so [`pin_zoom_primary`] and
    /// [`pin_shared_points`] leave both commands with the shortcut. Where the set `before` the edit was still to be
    /// pinned (it was full), pins it instead. Returns whether it added an entry. `p` and `is_app` are those of
    /// [`pin_default`].
    pub(crate) fn keep_shared_defaults(before: &Overrides, edited: &mut Overrides, p: Platform, is_app: &dyn Fn(&str) -> bool) -> bool {
        let tool = format!("tool:{}", vectorcraft_tools::shared::ID);
        let mut keep = |command: &str, pin: &dyn Fn(&mut Overrides) -> DefaultPin| {
            let unpinned = pin(&mut before.clone()) != DefaultPin::Nothing;
            let added = pin(edited) == DefaultPin::Added;
            if added && !unpinned {
                edited.insert(command, super::defaults_of(command, p).iter().map(ToString::to_string).collect());
            }
            added
        };
        let zoom = keep("view.zoomIn", &|o| pin_zoom_primary(o, p, is_app));
        keep(&tool, &|o| pin_shared_points(o, p, is_app)) || zoom
    }

    /// Gives `command` the entry `kept` when it has none and the set gives its default `chord` to another command than
    /// `sharer`, in an entry the keymap reads ([`super::read_entries`]). `p` compares chords as the platform matches
    /// them: outside macOS Control is Command, and macOS keeps the two apart. `is_app` says whether a command competes
    /// on the document canvas (an app-scope command, a dynamic menu row) rather than in a panel, context or dialog.
    fn pin_default(
        overrides: &mut Overrides,
        command: &str,
        chord: &str,
        kept: Vec<String>,
        sharer: Option<&str>,
        p: Platform,
        is_app: &dyn Fn(&str) -> bool,
    ) -> DefaultPin {
        if overrides.iter().any(|(key, _)| same_command(key, command)) {
            return DefaultPin::Nothing;
        }
        let Some(taken) = vc_binding(chord).map(|b| b.trigger.effective(p)) else { return DefaultPin::Nothing };
        let assigned = super::read_entries(overrides).any(|(other, texts)| {
            let other = other.key();
            sharer != Some(other.as_str())
                && texts
                    .iter()
                    .any(|text| Binding::parse(text).is_ok_and(|b| b.scope.as_ref().is_none_or(Scope::is_app) && b.trigger.effective(p) == taken))
                && is_app(&other)
        });
        if !assigned {
            return DefaultPin::Nothing;
        }
        if overrides.insert(command, kept) { DefaultPin::Added } else { DefaultPin::Full }
    }

    /// Reads VectorCraft chord text. `~` is the backtick key; `+` and `=` are one key: Plus alone,
    /// Equals with modifiers.
    pub(crate) fn parse_vc(text: &str) -> Option<Chord> {
        let text = text.trim();
        let (prefix, key) = if text == "+" {
            ("", "+")
        } else if let Some(mods) = text.strip_suffix("++") {
            (mods.trim_end_matches('+'), "+")
        } else {
            text.rsplit_once('+').unwrap_or(("", text))
        };
        let with = |k: &str| if prefix.is_empty() { k.to_string() } else { format!("{prefix}+{k}") };
        let chord = match key {
            "+" | "=" => {
                let mods =
                    if prefix.is_empty() { Mods { cmd: false, ctrl: false, alt: false, shift: false } } else { Chord::parse(&with("A")).ok()?.mods };
                Chord::new(mods, Key::Equals)
            }
            "~" => Chord::parse(&with("`")).ok()?,
            _ => Chord::parse(text).ok()?,
        };
        Some(Chord::new(chord.mods, plus_rule(chord.mods, chord.key)))
    }

    /// VectorCraft text → the crate's. Text both read as one chord stays as written (`Comma`,
    /// `Ctrl+Cmd+H`), so it is saved back as the user wrote it; text neither reads is kept for
    /// `Keymap::problems`.
    fn vc_to_crate(text: &str) -> String {
        if text.trim().is_empty() {
            return String::new();
        }
        match parse_vc(text) {
            Some(c) if Binding::parse(text).is_ok_and(|b| b == Binding::new(c)) => text.to_string(),
            Some(c) => c.to_string(),
            None => text.to_string(),
        }
    }

    /// The overrides of the map form (`entry key → one text`) or the crate's list form
    /// (`[{command, keys}]`).
    pub(crate) fn from_value(v: Value) -> Overrides {
        let entries: Vec<(String, Value)> = match v {
            Value::Object(m) => m.into_iter().collect(),
            Value::Array(items) => items
                .into_iter()
                .filter_map(|item| {
                    let command = item.get("command").and_then(Value::as_str)?.to_string();
                    Some((command, item.get("keys").cloned().unwrap_or(Value::Array(vec![]))))
                })
                .collect(),
            other => return Overrides::deserialize(other).unwrap_or_default(),
        };
        let map: Map<String, Value> = entries.into_iter().map(|(k, v)| (stored_key(&k), first_text(v))).collect();
        Overrides::deserialize(Value::Object(map)).unwrap_or_default()
    }

    /// One text in the crate's spelling; values that are not text are left for the crate to
    /// report.
    fn first_text(v: Value) -> Value {
        match v {
            Value::String(s) => Value::String(vc_to_crate(&s)),
            Value::Array(items) => match items.into_iter().next() {
                None => Value::Array(vec![]),
                Some(Value::String(s)) => Value::String(vc_to_crate(&s)),
                Some(other) => Value::Array(vec![other]),
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UiState;
    use craft::keymap::{Active, Keymap, Lookup, Scopes, Trigger};

    /// Every command these tests name runs on the document canvas.
    fn app_scope(_: &str) -> bool {
        true
    }

    /// The settings of an earlier version: the three old keys in place of `shortcut_sets`.
    fn old_file(keys: Value, set: Option<&str>) -> UiState {
        let mut raw = serde_json::to_value(UiState::default()).unwrap();
        if let Some(o) = raw.as_object_mut() {
            o.remove("shortcut_sets");
        }
        raw["shortcut_overrides"] = keys;
        if let Some(set) = set {
            raw["shortcut_set"] = json!(set);
        }
        // A loaded file's old keys become the sets as the settings are sanitized.
        serde_json::from_value::<UiState>(raw).unwrap().sanitized()
    }

    fn active(ui: &UiState) -> &Overrides {
        ui.shortcut_sets.active_overrides(&shortcut_editor::BUILTINS)
    }

    fn texts<'a>(ov: &'a Overrides, key: &str) -> Option<Vec<&'a str>> {
        ov.get(key).map(|t| t.iter().map(String::as_str).collect())
    }

    /// A settings file in each earlier form loads into the same sets, and this version's file
    /// loads back equal.
    #[test]
    fn older_versions_read_the_saved_overrides() {
        let map = json!({
            "tool:pen": "Shift+9",
            "edit.preferences": "",
            "panel:layers": "Cmd+Alt+Shift+F7",
            "view.grid": "Cmd+Period",
            "tool:curvature": "Shift+~",
        });
        let list = json!([
            {"command": "tool:pen", "keys": ["Shift+9"]},
            {"command": "edit.preferences", "keys": []},
            {"command": "panel:layers", "keys": ["Cmd+Alt+Shift+F7"]},
            {"command": "view.grid", "keys": ["Cmd+Period"]},
            {"command": "tool:curvature", "keys": ["Shift+~"]},
        ]);
        let old_name = shortcut_editor::LEGACY_PRESETS[0].0;
        let named = old_file(map.clone(), Some(old_name));
        for ui in [old_file(map, None), old_file(list, None), named.clone()] {
            let ov = active(&ui);
            assert_eq!(texts(ov, "tool:pen"), Some(vec!["Shift+9"]));
            assert!(ov.get("edit.preferences").is_none_or(|t| t.iter().all(String::is_empty)));
            assert_eq!(texts(ov, &stored_key("panel:layers")), Some(vec!["Cmd+Alt+Shift+F7"]));
            assert_eq!(texts(ov, "tool:curvature"), Some(vec!["Shift+`"]));
        }
        let back: UiState = serde_json::from_value(serde_json::to_value(&named).unwrap()).unwrap();
        assert_eq!(back.shortcut_sets.active(), named.shortcut_sets.active());
        assert_eq!(active(&back), active(&named));
    }

    /// A hand-edited value that is not text drops that entry, not every preference.
    #[test]
    fn a_bad_override_value_keeps_the_other_preferences() {
        let mut raw = serde_json::to_value(UiState { control_bar: true, ..Default::default() }).unwrap();
        if let Some(o) = raw.as_object_mut() {
            o.remove("shortcut_sets");
        }
        raw["shortcut_overrides"] = json!({"x": 5, "tool:pen": "Shift+9"});
        let ui = serde_json::from_value::<UiState>(raw).unwrap().sanitized();
        assert!(ui.control_bar);
        assert!(active(&ui).get("x").is_none());
        assert_eq!(texts(active(&ui), "tool:pen"), Some(vec!["Shift+9"]));
    }

    #[test]
    fn curvature_keeps_shift_tilde_and_plus_is_one_key() {
        let ov = stored::from_value(json!({"tool:curvature": "Shift+~", "tool:addAnchor": "=", "view.zoomIn": "Cmd++"}));
        assert_eq!(texts(&ov, "tool:curvature"), Some(vec!["Shift+`"]));
        assert_eq!(stored::parse_vc("Shift+~"), Some(Chord::parse("Shift+`").unwrap()));
        for t in ["+", "="] {
            assert_eq!(stored::parse_vc(t), Some(Chord::plain(Key::Plus)), "{t}");
        }
        for t in ["Cmd++", "Cmd+="] {
            assert_eq!(stored::parse_vc(t), Some(Chord::new(Mods::CMD, Key::Equals)), "{t}");
        }
        let one = |key: &str| ov.get(key).and_then(|t| t.first()).and_then(|t| stored::parse_vc(t));
        assert_eq!(one("tool:addAnchor"), Some(Chord::plain(Key::Plus)));
        assert_eq!(one("view.zoomIn"), Some(Chord::new(Mods::CMD, Key::Equals)));
        assert_eq!(chord_text("Cmd+,"), Chord::new(Mods::CMD, Key::Comma).display(platform()));
    }

    #[test]
    fn the_default_shortcuts_do_not_conflict() {
        // One snapshot: tests running beside this one install and remove plug-ins.
        let snapshot = shortcut_editor::snapshot();
        for p in [Platform::Windows, Platform::Linux, Platform::Mac] {
            let km = Keymap::new(catalog_defs(p, &snapshot), Scopes::new(), p).with_reserved(craft::keymap::reserved::system(p));
            // The one shared default: Superscript and Zoom In both have Cmd+Shift+=, and the keymap runs the one that
            // is enabled. Any other shared default between them is a conflict.
            let shifted = Trigger::single(stored::parse_vc("Cmd+Shift+=").unwrap()).effective(p);
            let shared_zoom = |c: &craft::keymap::Conflict| {
                c.chord == shifted
                    && matches!((c.a.0.id.as_str(), c.b.0.id.as_str()), ("type.superscript", "view.zoomIn") | ("view.zoomIn", "type.superscript"))
                    && km.twins_in(c)
            };
            let conflicts: Vec<_> = km.conflicts().into_iter().filter(|c| !shared_zoom(c)).collect();
            assert_eq!(conflicts, vec![], "{p:?}");
            assert_eq!(km.problems(), vec![], "{p:?}");
            assert_eq!(km.catalog().len(), snapshot.entries.len(), "{p:?}: every entry is bindable");
            for e in snapshot.entries.iter() {
                // A default that no longer reads would show in the menus but never run.
                assert!(shortcut_editor::default_on(&e.key, p).is_none_or(|d| stored::parse_vc(d).is_some()), "{p:?} {}", e.key);
                let want = defaults_of(&e.key, p);
                let got = km.default_bindings(&command_in(&e.key, &snapshot.effects));
                assert_eq!(got, want, "{p:?} {}", e.key);
                assert!(want.iter().all(|b| !km.reserves(&b.trigger)), "{p:?} {}: a default on a reserved chord", e.key);
            }
            let clear = km.default_bindings(&command_of("edit.clear"));
            assert!(clear.contains(&vc_binding("Backspace").unwrap()), "{p:?}: Clear has Backspace");
        }
    }

    /// The Layers panel takes its lock key from the window while its rows have the keys, so no command has it by default
    /// and no platform reserves it.
    #[test]
    fn the_layers_panels_lock_key_is_no_default_shortcut() {
        let key = crate::panels::layers::LOCK_KEY;
        let snapshot = shortcut_editor::snapshot();
        for p in [Platform::Windows, Platform::Linux, Platform::Mac] {
            let taken = |b: &Binding| b.trigger.chord().is_some_and(|chord| chord.effective(p) == key.effective(p));
            let commands: Vec<_> = snapshot.entries.iter().filter(|e| defaults_of(&e.key, p).iter().any(taken)).map(|e| &e.key).collect();
            assert!(commands.is_empty(), "{p:?}: {} also runs {commands:?}", key.portable());
            assert!(craft::keymap::reserved::system(p).iter().all(|r| r.effective(p) != key.effective(p)), "{p:?} reserves it");
        }
    }

    /// The alias rule of the loader: Cut, Copy and Paste carry F2, F3 and F4 off macOS, unless a
    /// saved assignment gives the key to another command without touching them.
    #[test]
    fn edit_function_keys_follow_platform_and_reset_restores_both_bindings() {
        let snapshot = shortcut_editor::snapshot();
        let run = |km: &Keymap, text: &str| match km.lookup(&stored::parse_vc(text).unwrap(), false, &Active::NONE) {
            Lookup::Run(c) => Some(c),
            _ => None,
        };
        for p in [Platform::Windows, Platform::Linux, Platform::Mac] {
            for (alias, edit, primary) in [("F2", "edit.cut", "Cmd+X"), ("F3", "edit.copy", "Cmd+C"), ("F4", "edit.paste", "Cmd+V")] {
                let keymap = |sets: &craft::keymap::Profiles| {
                    Keymap::new(catalog_defs(p, &snapshot), Scopes::new(), p)
                        .with_overrides(sets.active_overrides(&shortcut_editor::BUILTINS).clone())
                };
                let kept = keymap(&stored::legacy_on(&json!({}), None, &Value::Null, p));
                assert_eq!(run(&kept, alias), (!p.is_mac()).then(|| command_of(edit)), "{p:?} {alias} default");
                assert_eq!(run(&kept, primary), Some(command_of(edit)), "{p:?} {primary}");
                let moved = keymap(&stored::legacy_on(&json!({"tool:pen": alias}), None, &Value::Null, p));
                assert_eq!(run(&moved, alias), Some(command_of("tool:pen")), "{p:?} saved {alias}");
                assert_eq!(run(&moved, primary), Some(command_of(edit)), "{p:?} primary {edit} stays");
            }
        }
    }

    /// An old file's mouse-button binding goes before the alias rule runs, so Cut, Copy and Paste
    /// load as if they had no saved binding and do not take back the function key another entry has.
    #[test]
    fn old_mouse_button_bindings_go_before_the_function_key_rule() {
        for p in [Platform::Windows, Platform::Linux, Platform::Mac] {
            for (alias, edit) in [("F2", "edit.cut"), ("F3", "edit.copy"), ("F4", "edit.paste")] {
                let clicked = stored::legacy_on(&json!({edit: "Shift+MMB", "tool:pen": alias}), None, &Value::Null, p);
                let plain = stored::legacy_on(&json!({"tool:pen": alias}), None, &Value::Null, p);
                assert_eq!(clicked, plain, "{p:?} {edit}");
            }
        }
    }

    #[test]
    fn old_hold_shortcuts_load_as_hold_bindings() {
        let sets = stored::legacy(&json!({}), Some(shortcut_editor::LEGACY_PRESETS[0].0), &json!({"tool:pen": "P"}));
        let ov = sets.active_overrides(&shortcut_editor::BUILTINS);
        let pen = texts(ov, "tool:pen").unwrap();
        assert!(pen.len() > 1, "the single binding stays beside the hold: {pen:?}");
        assert_eq!(pen.last(), Some(&"Hold P"));
        assert!(Trigger::parse("Hold P").is_ok_and(|t| t.is_hold()));
    }

    /// A saved set that gave Cmd+Shift+= to Fit All keeps that assignment and gets Zoom In on Cmd+=; the comparison
    /// follows the platform's modifiers, so Windows' and Linux's Control is Command while macOS keeps it distinct.
    #[test]
    fn the_zoom_pin_follows_the_platform_and_keeps_explicit_overrides() {
        for (p, saved) in [(Platform::Windows, "Ctrl+Shift+="), (Platform::Linux, "Ctrl+Shift+="), (Platform::Mac, "Cmd+Shift+=")] {
            let mut ov = stored::from_value(json!({"view.fitAll": saved}));
            stored::pin_zoom_primary(&mut ov, p, &app_scope);
            assert_eq!(texts(&ov, "view.zoomIn"), Some(vec!["Cmd+="]), "{p:?}");
            assert_eq!(texts(&ov, "view.fitAll"), Some(vec![saved]), "{p:?}: the saved assignment stays");
        }
        let mut mac = stored::from_value(json!({"view.fitAll": "Ctrl+Shift+="}));
        stored::pin_zoom_primary(&mut mac, Platform::Mac, &app_scope);
        assert!(mac.get("view.zoomIn").is_none(), "on macOS Control is not Command");
        let mut explicit = stored::from_value(json!({"view.zoomIn": "", "view.fitAll": "Cmd+Shift+="}));
        stored::pin_zoom_primary(&mut explicit, Platform::Windows, &app_scope);
        assert_eq!(texts(&explicit, "view.zoomIn"), Some(vec![]), "an explicit no-shortcut entry stays");
    }

    /// `view.zoomIn {}` is Zoom In to the keymap: the pin adds no canonical entry that would shadow its saved F8.
    #[test]
    fn an_equivalent_zoom_in_key_keeps_its_saved_binding() {
        let mut ov = stored::from_value(json!({"view.zoomIn {}": "F8", "view.fitAll": "Cmd+Shift+="}));
        assert_eq!(stored::pin_zoom_primary(&mut ov, Platform::Windows, &app_scope), stored::DefaultPin::Nothing);
        assert_eq!(texts(&ov, "view.zoomIn {}"), Some(vec!["F8"]));
        assert!(ov.get("view.zoomIn").is_none(), "no canonical entry is added");
    }

    /// A set that gives Shift+A to another command leaves the Shared Points tool without a shortcut. A hold of Shift+A,
    /// a key in a dialog and an entry of the tool's own leave the set as it is.
    #[test]
    fn a_set_that_gives_shift_a_away_leaves_shared_points_without_a_shortcut() {
        let mut taken = stored::from_value(json!({"tool:pen": "Shift+A"}));
        assert_eq!(stored::pin_shared_points(&mut taken, Platform::Windows, &|_| false), stored::DefaultPin::Nothing, "a dialog's key");
        for p in [Platform::Windows, Platform::Linux, Platform::Mac] {
            let mut ov = taken.clone();
            assert_eq!(stored::pin_shared_points(&mut ov, p, &app_scope), stored::DefaultPin::Added, "{p:?}");
            assert_eq!(texts(&ov, "tool:sharedPoints"), Some(vec![]), "{p:?}");
            assert_eq!(texts(&ov, "tool:pen"), Some(vec!["Shift+A"]), "{p:?}: the saved assignment stays");
            assert_eq!(stored::pin_shared_points(&mut ov, p, &app_scope), stored::DefaultPin::Nothing, "{p:?}: only once");
        }
        for kept in [json!({"tool:pen": "Shift+A", "tool:sharedPoints": "Shift+9"}), json!({"tool:pen": "Hold Shift+A"}), json!({"tool:pen": "A"})] {
            let mut ov = stored::from_value(kept.clone());
            let before = ov.clone();
            assert_eq!(stored::pin_shared_points(&mut ov, Platform::Windows, &app_scope), stored::DefaultPin::Nothing, "{kept}");
            assert_eq!(ov, before, "{kept}");
        }
    }

    /// A second spelling of a command that has a plain entry is not read, so a newer default it holds is not given away.
    /// Alone, that spelling is read.
    #[test]
    fn an_entry_the_keymap_does_not_read_gives_no_newer_default_away() {
        let p = Platform::Windows;
        let shared_points = |ov: &mut Overrides| stored::pin_shared_points(ov, p, &app_scope);
        let mut shadowed = stored::from_value(json!({"view.grid": "F8", "view.grid {}": "Shift+A"}));
        assert_eq!(texts(&shadowed, "view.grid {}"), Some(vec!["Shift+A"]), "both spellings are in the set");
        assert_eq!(shared_points(&mut shadowed), stored::DefaultPin::Nothing);
        assert!(shadowed.get("tool:sharedPoints").is_none(), "the tool keeps Shift+A");
        let mut zoom = stored::from_value(json!({"view.grid": "F8", "view.grid {}": "Cmd+Shift+="}));
        assert_eq!(stored::pin_zoom_primary(&mut zoom, p, &app_scope), stored::DefaultPin::Nothing);
        let mut alone = stored::from_value(json!({"view.grid {}": "Shift+A"}));
        assert_eq!(shared_points(&mut alone), stored::DefaultPin::Added);
    }

    /// An edit that gives Shift+A or Cmd+Shift+= to another command too leaves both with it, and the next pin does not
    /// take it away. A set that was too full to pin before the edit is pinned after it.
    #[test]
    fn an_edit_that_shares_a_newer_default_keeps_it_shared() {
        let p = Platform::Windows;
        let shared = stored::from_value(json!({"tool:pen": "Shift+A", "view.fitAll": "Cmd+Shift+="}));
        let mut edited = shared.clone();
        assert!(stored::keep_shared_defaults(&Overrides::new(), &mut edited, p, &app_scope));
        assert_eq!(texts(&edited, "tool:sharedPoints"), Some(vec!["Shift+A"]));
        assert!(texts(&edited, "view.zoomIn").is_some_and(|t| t.contains(&"Cmd+Shift+=")), "Zoom In keeps the shifted key");
        assert_eq!(stored::pin_shared_points(&mut edited, p, &app_scope), stored::DefaultPin::Nothing);
        assert_eq!(stored::pin_zoom_primary(&mut edited, p, &app_scope), stored::DefaultPin::Nothing);
        let mut unpinned = shared.clone();
        assert!(stored::keep_shared_defaults(&shared, &mut unpinned, p, &app_scope));
        assert_eq!(texts(&unpinned, "tool:sharedPoints"), Some(vec![]));
        assert_eq!(texts(&unpinned, "view.zoomIn"), Some(vec!["Cmd+="]));
    }

    /// Superscript's own Cmd+Shift+=, which a hold shortcut writes beside the hold, is not a reassignment: Zoom In
    /// keeps its shifted default.
    #[test]
    fn a_superscript_hold_does_not_unpin_zoom() {
        let mut ov = stored::from_value(json!({"type.superscript": "Cmd+Shift+="}));
        stored::add_holds(&mut ov, &json!({"type.superscript": "P"}));
        assert!(texts(&ov, "type.superscript").is_some_and(|t| t.contains(&"Cmd+Shift+=")));
        assert_eq!(stored::pin_zoom_primary(&mut ov, Platform::Windows, &app_scope), stored::DefaultPin::Nothing, "nothing to pin");
        assert!(ov.get("view.zoomIn").is_none(), "Zoom In keeps its shared default");
    }

    /// A legacy set that gave Zoom In a hold and Cmd+Shift+= to Fit All keeps both: the hold expands Zoom In's old
    /// defaults, without the shifted alias.
    #[test]
    fn a_legacy_zoom_hold_keeps_fit_alls_shifted_chord() {
        let sets = stored::legacy_on(&json!({"view.fitAll": "Cmd+Shift+="}), None, &json!({"view.zoomIn": "P"}), Platform::Windows);
        let ov = sets.active_overrides(&shortcut_editor::BUILTINS);
        assert_eq!(texts(ov, "view.fitAll"), Some(vec!["Cmd+Shift+="]));
        let zoom = texts(ov, "view.zoomIn").unwrap();
        assert!(zoom.contains(&"Cmd+="), "Zoom In keeps Cmd+=: {zoom:?}");
        assert!(!zoom.contains(&"Cmd+Shift+="), "and not the shifted alias: {zoom:?}");
        assert!(zoom.iter().any(|t| t.starts_with("Hold ")), "and keeps the hold: {zoom:?}");
    }
}
