//! Action Studio panel: the commands the active document records as they run
//! ([`vectorcraft_doc::ActionStudio`]), as a list of entries and groups that can be renamed,
//! rearranged, locked and played back. Everything the list holds lives with the session;
//! the panel runs the `actionStudio.*` commands for its changes and reads the list back from
//! the document's state. Playback Options are the Actions panel's, shared: the settings
//! menu opens that same dialog, and stepped playback follows it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft::behavior::{DisplayOrder, EditEvent, IconId, ItemSource, Selection};
use craft::keymap::CommandRef;
use craft::theme::variant::Tone;
use craft::theme::{ControlSize, Srgba};
use craft::ui::buttons::IconButton;
use craft::ui::choice::{self, SwatchWidth};
use craft::ui::contract::{
    Bind, CollectionEvent, Politeness, Props as _, ReorderRule, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Sizing, announce,
    request_rename,
};
use craft::ui::display::Icon;
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow, TreeLeaves};
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{Env, with_env};
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::style::StyleCx;
use egui::{Color32, Rect, Ui};
use serde_json::{Value, json};
use vectorcraft_color::value::hex_with_alpha;
use vectorcraft_doc::{ActionStudio, Document, LiveEntry, LiveNode, Lock};

use crate::VectorcraftApp;
use crate::panels::actions::PlaybackSpeed;

mod amounts;
pub(crate) use amounts::key as amounts_key;
use amounts::{Amounts, Change};

/// The panel's id in the dock and the Window menu.
pub const ID: &str = "actionStudio";

/// The Action Studio panel's session state, which is not saved.
#[derive(Clone, Debug, Default)]
pub struct ActionStudioUi {
    /// The document version `(uid, reverts)` the selection and playback belong to: entry
    /// ids restart at 1 in each document and reverting resets the list, so both are dropped
    /// when another document comes to the front or the active document reverts.
    pub doc: Option<(u64, u64)>,
    /// The selected entry or group.
    pub selection: Selection<u64>,
    /// Whether the user picked the selection themselves for this document: cleared when a
    /// new entry is recorded or when the selection leaves the list.
    pub manual: bool,
    /// The greatest entry id the panel has seen: a larger one means a new entry was
    /// recorded since the last frame.
    pub seen: u64,
    /// A group playback stepping through its entries, one at a time.
    pub playing: Option<LivePlaying>,
    /// The number of entries played since the last announcement. The panel announces it in its own
    /// window after drawing. If the panel is hidden, `advance_playback` announces it.
    pub played: Option<usize>,
    /// A command-type pause change, or entries removed by unlocking, to announce in the panel's
    /// window after drawing.
    notice: Option<String>,
}

/// What screen readers hear when a playback of `count` entries ends.
fn played_text(count: usize) -> String {
    if count == 1 { tl!("1 item played").to_string() } else { crate::i18n::fmt(tl!("{n} items played"), &[("n", &count.to_string())]) }
}

/// Adds a nonzero playback count to the one waiting to be announced and requests a repaint when a UI context is
/// available.
fn queue_played(app: &mut VectorcraftApp, count: usize) {
    if count > 0 {
        *app.ui.action_studio_ui.played.get_or_insert(0) += count;
        if let Some(ctx) = app.ui_ctx.as_ref() {
            ctx.request_repaint();
        }
    }
}

/// A stepped playback in progress: the document version `(uid, reverts)` it plays in, the
/// entries still to play and when the next one runs (seconds on the egui clock).
/// `pause_pending` marks that a step just ran: the pause before the next step starts in
/// the following frame, as ordinary Actions start theirs, so a slow step does not shorten it.
#[derive(Clone, Debug)]
pub struct LivePlaying {
    pub document: (u64, u64),
    pub entries: Vec<u64>,
    pub next: usize,
    pub due: f64,
    pub pause_pending: bool,
}

/// One shown row of the list: an entry, or a group with its children under it.
#[derive(Clone, Debug)]
struct Row {
    key: u64,
    depth: usize,
    group: bool,
    open: bool,
    name: String,
    detail: String,
    lock: Lock,
    /// Whether recording of the entry's command is paused, by this entry or by another one of
    /// the same command. Always false for a group.
    paused: bool,
    /// Whether `detail` starts with how much the entry changes, as the distances of a move.
    measured: bool,
    /// A paint entry's recorded colour, for its swatch and editor.
    swatch: Option<Swatch>,
    /// An effect entry's effect id, when the catalog still holds it.
    effect: Option<String>,
}

/// A recorded colour: the shown hex code and the colour it paints.
#[derive(Clone, Debug)]
struct Swatch {
    hex: String,
    color: Color32,
}

impl Row {
    fn entry(&self) -> bool {
        !self.group
    }
}

/// The shown rows as the list's source: groups report their children and open state.
struct Rows<'a> {
    rows: &'a [Row],
}

impl DisplayOrder<u64> for Rows<'_> {
    fn len(&self) -> usize {
        self.rows.len()
    }
    fn key(&self, at: usize) -> u64 {
        self.rows[at].key
    }
    fn depth(&self, at: usize) -> usize {
        self.rows[at].depth
    }
    fn has_children(&self, at: usize) -> bool {
        self.rows[at].group
    }
    fn open(&self, at: usize) -> bool {
        self.rows[at].open
    }
    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        Some(self.rows[at].name.as_str().into())
    }
}

impl ItemSource<u64> for Rows<'_> {}

/// The display label for an entry's name: default command labels are translated for the
/// current interface language, while user-renamed labels stay verbatim.
fn entry_display_name<'a>(name: &'a str, command: &str) -> &'a str {
    if vectorcraft_engine::cmd::find_command(command).is_some_and(|spec| spec.label == name) { crate::i18n::t(name) } else { name }
}

/// The rows the list shows for `live`: each group, then its children unless it is collapsed. Without `amounts` the rows
/// of transforms leave out how much they change.
fn flatten(live: &ActionStudio, doc: &Document, amounts: Option<&Amounts<'_>>) -> Vec<Row> {
    let paused = paused_commands(live);
    let mut rows = Vec::new();
    for node in &live.nodes {
        match node {
            LiveNode::Entry(e) => rows.push(entry_row(e, 0, doc, amounts, &paused)),
            LiveNode::Group(g) => {
                // A collapsed group says what its hidden entries would.
                let hides_paused = g.collapsed && g.children.iter().any(|e| paused.contains(e.command.as_str()));
                rows.push(Row {
                    key: g.id,
                    depth: 0,
                    group: true,
                    open: !g.collapsed,
                    name: g.name.clone(),
                    detail: group_detail(g.children.len(), &g.hotkey, g.lock, hides_paused),
                    lock: g.lock,
                    paused: false,
                    measured: false,
                    swatch: None,
                    effect: None,
                });
                if !g.collapsed {
                    rows.extend(g.children.iter().map(|e| entry_row(e, 1, doc, amounts, &paused)));
                }
            }
        }
    }
    rows
}

/// The row of one entry, `depth` levels in. `paused` holds the commands [`paused_commands`] names.
fn entry_row(e: &LiveEntry, depth: usize, doc: &Document, amounts: Option<&Amounts<'_>>, paused: &HashSet<&str>) -> Row {
    let paused = paused.contains(e.command.as_str());
    let (name, detail) = entry_parts(entry_display_name(&e.name, &e.command), &e.command, &e.params, doc, &e.hotkey, e.lock, paused);
    let (name, amount) = with_amount(name, e, amounts);
    let measured = amount.is_some();
    let detail = amount.into_iter().chain(Some(detail).filter(|detail| !detail.is_empty())).collect::<Vec<_>>().join(" ");
    Row {
        key: e.id,
        depth,
        group: false,
        open: false,
        name,
        detail,
        lock: e.lock,
        paused,
        measured,
        swatch: entry_swatch(&e.command, &e.params, doc),
        effect: entry_effect(&e.command, &e.params),
    }
}

/// An entry's shown `name` and how much the entry changes, in `amounts`. The name of a command that opens a dialog
/// loses its ellipsis before an amount.
fn with_amount(name: String, e: &LiveEntry, amounts: Option<&Amounts<'_>>) -> (String, Option<String>) {
    let amount = amounts.and_then(|amounts| amounts.text(&e.command, &e.params));
    let own = amount.is_none() || is_renamed(&e.name, &e.command);
    (if own { name } else { without_ellipsis(&name).to_string() }, amount)
}

fn without_ellipsis(name: &str) -> &str {
    name.trim_end_matches('\u{2026}').trim_end()
}

/// Whether `name` is one that the user gave an entry of `command`, and not the command's label.
fn is_renamed(name: &str, command: &str) -> bool {
    vectorcraft_engine::cmd::find_command(command).is_none_or(|spec| name != spec.label && name != crate::i18n::t(spec.label))
}

/// Every entry of the list, those inside groups included.
fn all_entries(live: &ActionStudio) -> impl Iterator<Item = &LiveEntry> {
    live.nodes.iter().flat_map(|node| match node {
        LiveNode::Entry(e) => std::slice::from_ref(e),
        LiveNode::Group(g) => g.children.as_slice(),
    })
}

/// The commands whose recording is paused: those of the entries with a set pause field.
fn paused_commands(live: &ActionStudio) -> HashSet<&str> {
    all_entries(live).filter(|e| e.pause_type).map(|e| e.command.as_str()).collect()
}

/// A paint entry's recorded colour as the shown hex and the colour it paints: `None`
/// for other commands and for paints with no single colour.
fn entry_swatch(command: &str, params: &serde_json::Value, doc: &Document) -> Option<Swatch> {
    let hex = color_detail(command, params, doc)?;
    let color = parse_hex_color(&hex)?;
    Some(Swatch { hex, color })
}

/// An effect entry's effect id (or `"object.vectorHalftone"` for Vector Halftone): only those
/// rows open settings.
fn entry_effect(command: &str, params: &serde_json::Value) -> Option<String> {
    if command == "object.vectorHalftone" {
        return Some(command.to_string());
    }
    if !matches!(command, "effect.apply" | "appearance.addEffect") {
        return None;
    }
    let id = params.get("effect")?.as_str()?;
    vectorcraft_effects::effect_info(id)?;
    Some(id.to_string())
}

/// A `#rrggbb` hex code (with or without the `#`, either case) as an opaque colour.
fn parse_hex_color(hex: &str) -> Option<Color32> {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some(Color32::from_rgb(channel(0)?, channel(2)?, channel(4)?))
}

/// A colour as an uppercase `#rrggbb` hex code.
#[cfg(test)]
fn hex_of_color(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

fn child_count(n: &usize) -> String {
    crate::i18n::fmt(tl!("{n} entries"), &[("n", &n.to_string())])
}

fn lock_detail(lock: Lock) -> Option<&'static str> {
    match lock {
        Lock::None => None,
        Lock::History => Some(tl!("history lock")),
        Lock::Full => Some(tl!("lock")),
    }
}

/// The commands that transform the selection and take a `copy` switch: their rows name
/// the copy in the detail when it is set.
const TRANSFORM_COMMANDS: [&str; 8] =
    ["object.transform", "object.move", "object.nudge", "object.rotate", "object.scale", "object.reflect", "object.shear", "object.transformAgain"];

/// What an entry does more exactly than its command says: the kind of a matrix transform, the type of an effect, or
/// `none` for a cleared fill or stroke.
fn descriptor(command: &str, params: &serde_json::Value, doc: &Document) -> Option<String> {
    transform_kind(command, params)
        .or_else(|| effect_detail(command, params))
        .or_else(|| color_detail(command, params, doc).filter(|color| parse_hex_color(color).is_none()))
}

/// A row's shown name and its bracketed extras on the same line. The most specific
/// descriptor leads: a transform's kind, `none` for a cleared fill or stroke, or an
/// effect's type. Solid fill and stroke colors keep their recorded command name (no
/// six-character hex code) beside their color swatch. The recorded command's label moves
/// into the brackets behind a leading descriptor (`Rotate [Transform]`), then whether a
/// transform copies, the hotkey, the lock and whether recording of the command is paused.
/// A name that the user gave the entry leads, with the descriptor in the brackets.
/// Rows with none of those show the recorded name alone.
fn entry_parts(
    name: &str,
    command: &str,
    params: &serde_json::Value,
    doc: &Document,
    hotkey: &Option<String>,
    lock: Lock,
    paused: bool,
) -> (String, String) {
    let copies = TRANSFORM_COMMANDS.contains(&command) && params.get("copy").is_some_and(|copy| copy.as_bool().unwrap_or(false));
    let mut parts = Vec::new();
    let display = match descriptor(command, params, doc) {
        Some(descriptor) if is_renamed(name, command) => {
            parts.push(descriptor);
            name.to_string()
        }
        Some(descriptor) => {
            parts.push(name.to_string());
            descriptor
        }
        None => name.to_string(),
    };
    if copies {
        parts.push(tl!("copy").to_string());
    }
    push_state(&mut parts, hotkey, lock, paused);
    if parts.is_empty() { (display, String::new()) } else { (display, format!("[{}]", parts.join(" · "))) }
}

/// A fill or stroke colour as an uppercase `#rrggbb`, shown as the display renders it:
/// from a hex string, an RGB triple (0..1 or 0..255), a CMYK, gray or Lab object, or
/// a swatch name (a toolbar pick) resolved through the document, tint and all.
/// `none` when the paint is none (a set `none`, or a null swatch). Gradients and
/// patterns name no single colour, so they show nothing.
fn color_detail(command: &str, params: &serde_json::Value, doc: &Document) -> Option<String> {
    if !matches!(command, "paint.setFill" | "paint.setStroke") {
        return None;
    }
    if params.get("none").is_some_and(|none| none.as_bool().unwrap_or(false)) || params.get("swatch").is_some_and(serde_json::Value::is_null) {
        return Some(tl!("none").to_string());
    }
    hex_string(&color_value_of(command, params, doc)?)
}

/// Resolve a fill or stroke entry's recorded solid colour in its native colour model
/// (swatch link/tint, hex string, RGB array, CMYK, gray, or Lab object) without
/// round-tripping through display sRGB hex.
fn color_value_of(command: &str, params: &serde_json::Value, doc: &Document) -> Option<vectorcraft_color::Color> {
    if !matches!(command, "paint.setFill" | "paint.setStroke") {
        return None;
    }
    if params.get("none").is_some_and(|none| none.as_bool().unwrap_or(false)) || params.get("swatch").is_some_and(serde_json::Value::is_null) {
        return None;
    }
    if let Some(name) = params.get("swatch").and_then(serde_json::Value::as_str) {
        let tint = params.get("tint").and_then(serde_json::Value::as_f64).map(|t| (t / 100.0) as f32);
        return swatch_color(doc, name, tint);
    }
    let color = match params.get("color")? {
        serde_json::Value::String(s) if hex_with_alpha(s) => return None,
        serde_json::Value::String(s) => vectorcraft_color::Color::from_hex(s)?,
        serde_json::Value::Array(items) if items.len() == 3 => {
            let mut channel = [0.0f32; 3];
            for (i, item) in items.iter().enumerate() {
                channel[i] = item.as_f64()? as f32;
            }
            if channel.iter().any(|v| *v > 1.0) {
                for v in &mut channel {
                    *v /= 255.0;
                }
            }
            vectorcraft_color::Color::rgb(channel[0], channel[1], channel[2])
        }
        serde_json::Value::Object(map) => {
            let number = |key: &str| map.get(key).and_then(serde_json::Value::as_f64).map(|v| v as f32);
            if let (Some(c), Some(m), Some(y), Some(k)) = (number("c"), number("m"), number("y"), number("k")) {
                // One scale for the whole colour, as the commands read it: percent when
                // any component is above 1, else 0..1.
                let scale = if [c, m, y, k].iter().any(|v| *v > 1.0) { 100.0 } else { 1.0 };
                vectorcraft_color::Color::cmyk(c / scale, m / scale, y / scale, k / scale)
            } else if let Some(g) = number("gray") {
                vectorcraft_color::Color::gray(if g > 1.0 { g / 100.0 } else { g })
            } else if let (Some(l), Some(a), Some(b)) = (number("l"), number("a"), number("b")) {
                if map.contains_key("model") {
                    return None;
                }
                vectorcraft_color::Color::lab(l, a, b)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(color)
}

/// A swatch's native solid colour, resolved the way the commands apply it: a tint swatch
/// links to its base at its tint, a global or spot colour takes an explicit `tint`, and a
/// process colour is just its colour (a tinted one was refused when recorded). `None` for
/// swatches with no solid colour.
fn swatch_color(doc: &Document, name: &str, tint: Option<f32>) -> Option<vectorcraft_color::Color> {
    let swatch = doc.swatch(name)?;
    swatch.paint.color()?;
    let paint = match (doc.swatch_link(name), tint) {
        (Some((base, own)), _) => doc.tint_paint(&base, tint.unwrap_or(own))?,
        (None, None) => swatch.paint.clone(),
        (None, Some(_)) => return None,
    };
    match paint {
        vectorcraft_color::Paint::Solid { color, .. } => Some(color),
        _ => None,
    }
}

/// A colour as an uppercase `#rrggbb`, shown as the display renders it.
fn hex_string(color: &vectorcraft_color::Color) -> Option<String> {
    let [r, g, b] = color.to_rgb();
    if ![r, g, b].iter().all(|v| v.is_finite()) {
        return None;
    }
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some(format!("#{:02X}{:02X}{:02X}", channel(r), channel(g), channel(b)))
}

/// The kind of an `object.transform` matrix: moves, rotations (also with a uniform
/// scale), scales (also about a rotated frame, as a free-transform scale drag on a
/// turned object makes), single-axis mirrors and axis shears name themselves; anything
/// else stays a plain transform.
fn transform_kind(command: &str, params: &serde_json::Value) -> Option<String> {
    if command != "object.transform" {
        return None;
    }
    Change::of_matrix(params).map(|change| change.label().to_string())
}

/// An applied effect's type, from the effect catalog, in the interface language:
/// `effect.apply` and `appearance.addEffect` rows name it.
fn effect_detail(command: &str, params: &serde_json::Value) -> Option<String> {
    if !matches!(command, "effect.apply" | "appearance.addEffect") {
        return None;
    }
    let id = params.get("effect")?.as_str()?;
    crate::i18n::effect_name(crate::i18n::current(), id).or_else(|| {
        // Catalog labels end with an ellipsis, as the menus show them.
        Some(vectorcraft_effects::effect_info(id)?.label.trim_end_matches('\u{2026}').to_string())
    })
}

/// Adds what an entry's and a group's bracketed detail end with: the function key, the lock and
/// whether recording of a command is paused.
fn push_state(parts: &mut Vec<String>, hotkey: &Option<String>, lock: Lock, paused: bool) {
    parts.extend(hotkey.clone());
    parts.extend(lock_detail(lock).map(str::to_string));
    if paused {
        parts.push(tl!("recording paused").to_string());
    }
}

fn group_detail(count: usize, hotkey: &Option<String>, lock: Lock, paused: bool) -> String {
    let mut parts = vec![child_count(&count)];
    push_state(&mut parts, hotkey, lock, paused);
    format!("[{}]", parts.join(" · "))
}

/// Returns the horizontal position and vertical span of a group's link. The link runs from just
/// above the header's bottom edge, or from the top of the list when the header is above it, to the
/// center of the last visible child's row or the bottom of the list. `inset` measures the distance
/// to the center of the disclosure arrow's column from the leading edge of the row.
fn group_link(list: Rect, head: Option<Rect>, last: Rect, inset: f32, rtl: bool) -> (f32, egui::Rangef) {
    let x = if rtl { last.right() - inset } else { last.left() + inset };
    let top = head.map_or(list.top(), |head| list.top().max(head.bottom() - 1.0));
    (x, egui::Rangef::new(top, last.center().y.min(list.bottom())))
}

/// Finds the last child in group order whose row overlaps the list with positive area.
fn last_visible_child(list: Rect, children: &[u64], rects: &HashMap<u64, Rect>) -> Option<Rect> {
    children.iter().rev().filter_map(|id| rects.get(id).copied()).find(|rect| rect.intersect(list).is_positive())
}

/// Draws a link for each open group with a visible child. The line runs down the disclosure arrow's
/// column to the last visible child, with a gap for the chain icon at its midpoint. Drawing is
/// clipped to the list area.
fn paint_group_links(ui: &mut Ui, list: Rect, groups: &[(u64, Vec<u64>)], rows: &[(u64, Rect)]) {
    const ICON: f32 = 12.0;
    let rects: HashMap<u64, Rect> = rows.iter().copied().collect();
    let color = ui.visuals().text_color().gamma_multiply(0.5);
    let env = Env::of(ui);
    let rtl = env.direction.is_rtl();
    // A row starts with its padding and then the arrow's column, one control icon wide.
    let inset = {
        let control = StyleCx::of_env(ui.ctx(), &env).control();
        control.pad_x + control.icon * 0.5
    };
    let clip = ui.clip_rect();
    ui.set_clip_rect(clip.intersect(list));
    for (group_id, children) in groups {
        let Some(last) = last_visible_child(list, children, &rects) else { continue };
        let (x, line) = group_link(list, rects.get(group_id).copied(), last, inset, rtl);
        if line.max <= line.min {
            continue;
        }
        let icon = Rect::from_center_size(egui::pos2(x, line.center()), egui::Vec2::splat(ICON));
        for (from, to) in [(line.min, icon.top()), (icon.bottom(), line.max)] {
            if to > from {
                ui.painter().line_segment([egui::pos2(x, from), egui::pos2(x, to)], egui::Stroke::new(1.0, color));
            }
        }
        Icon::new(IconSpec::svg(IconId::new("link"))).show_at(ui, icon);
    }
    ui.set_clip_rect(clip);
}

/// Stores `params` with the color that the Color Picker gave entry `id`. Announces the color while the entry is still in
/// the list, and how many entries the history limit removed, if any. A refused change is an error and announces nothing.
pub(crate) fn set_color(app: &mut VectorcraftApp, id: u64, params: Value) -> Result<(), String> {
    let before = entry_count(app);
    app.run("actionStudio.setParams", json!({ "id": id, "params": params }))?;
    let swatch = app.session.active().and_then(|st| st.action_studio.find_entry(id).and_then(|e| entry_swatch(&e.command, &e.params, &st.doc)));
    let after = entry_count(app);
    // The history limit can remove the entry itself.
    let notice = match swatch {
        Some(swatch) => Some(with_removal(crate::i18n::fmt(tl!("Color changed to {color}"), &[("color", &swatch.hex)]), before, after)),
        None => history_removal_notice(before, after),
    };
    if let (Some(notice), Some(ctx)) = (notice, app.ui_ctx.as_ref()) {
        announce(ctx, notice, Politeness::Polite);
    }
    Ok(())
}

/// The name of a control in the row named `row`, which tells it from the same control in other rows.
fn row_control(label: &str, row: &str) -> String {
    format!("{label} ({row})")
}

/// Open the Color Picker used by Swatches for an entry's recorded colour, when it resolves to one.
fn open_color_editor(app: &mut VectorcraftApp, id: u64) {
    let color = app.session.active().and_then(|st| st.action_studio.find_entry(id).and_then(|e| color_value_of(&e.command, &e.params, &st.doc)));
    let Some(c) = color else {
        app.status("The entry has no single color to edit");
        return;
    };
    if let Err(e) = crate::dialogs::color_picker::open_for_action_studio(app, id, c) {
        app.status(e);
    }
}

/// What a row's menu or the footer asked for, run after the list's pass.
enum Act {
    Play(u64),
    Delete(u64),
    Hotkey(u64, Option<String>),
    SetLock(u64, Lock),
    /// Pause (true) or resume recording of an entry's command.
    PauseType(u64, bool),
    /// Resume recording of every command.
    ResumeTypes,
    Save(u64),
    /// Copy an entry's shown hex code to the clipboard.
    CopyColor(String),
    /// Open the colour editor for an entry.
    ColorEdit(u64),
    /// Open the effect's settings for an effect entry.
    EffectSettings(u64),
}

/// The recording rows of a list row's menu: an entry's checked Pause Recording of This Command,
/// and on every row, while a command is paused, the row that resumes them all.
fn pause_items(ui: &mut Ui, row: &Row, any_type_paused: bool, acts: &mut Vec<Act>) {
    if row.entry() && MenuItem::new(tl!("Pause Recording of This Command")).check(row.paused).show(ui).ran {
        acts.push(Act::PauseType(row.key, !row.paused));
    }
    if any_type_paused && MenuItem::new(tl!("Resume Recording All Command Types")).show(ui).ran {
        acts.push(Act::ResumeTypes);
    }
}

/// Changes the pause for entry `id`'s command type and queues a live region announcement.
/// A type stays paused while any entry's pause field is set, so resuming clears them all.
fn pause_type(app: &mut VectorcraftApp, id: u64, paused: bool) {
    let (command, before) = {
        let Some(live) = app.session.active().map(|st| &st.action_studio) else { return };
        let Some(entry) = live.find_entry(id) else { return };
        (entry.command.clone(), live.entry_count())
    };
    if let Err(e) = app.run("actionStudio.setPauseType", json!({ "id": id, "paused": paused, "sameType": !paused })) {
        app.status(e);
        return;
    }
    let label = vectorcraft_engine::cmd::find_command(&command).map_or(command.as_str(), |spec| crate::i18n::t(spec.label));
    let said = if paused { tl!("Command type paused: {command}") } else { tl!("Command type no longer paused: {command}") };
    pause_notice(app, before, crate::i18n::fmt(said, &[("command", label)]));
}

/// Clears all command-type pauses and queues a live region announcement.
fn resume_types(app: &mut VectorcraftApp) {
    let before = entry_count(app);
    match app.run("actionStudio.clearPauseTypes", json!({})) {
        Ok(_) => pause_notice(app, before, tl!("No command types are paused").to_string()),
        Err(e) => app.status(e),
    }
}

fn pause_notice(app: &mut VectorcraftApp, before: usize, notice: String) {
    app.ui.action_studio_ui.notice = Some(with_removal(notice, before, entry_count(app)));
}

/// `notice`, followed by how many entries the history limit removed, if any.
fn with_removal(notice: String, before: usize, after: usize) -> String {
    match history_removal_notice(before, after) {
        Some(removed) => format!("{notice}. {removed}"),
        None => notice,
    }
}

/// Draws the panel, handles input, and announces playback, pause changes and history removals.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    // The rows' color wells are wider than they are high.
    with_env(
        ui,
        |env| {
            env.values.set(SwatchWidth::Wide);
        },
        |ui| show_panel(app, ui),
    );
    if !ui.is_sizing_pass() {
        if let Some(count) = app.ui.action_studio_ui.played.take() {
            announce(ui.ctx(), played_text(count), Politeness::Polite);
        }
        if let Some(notice) = app.ui.action_studio_ui.notice.take() {
            announce(ui.ctx(), notice, Politeness::Polite);
        }
    }
}

fn show_panel(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(doc_key) = app.session.active().map(|st| (st.uid, st.reverts)) else {
        super::empty_state(ui, ID, tl!("No document"), tl!("Open a document to see its Action Studio list."));
        return;
    };
    let document = doc_key.0;
    // Entry ids restart at 1 per document and revert resets the list: a selection or
    // playback from another document or version would act on the wrong entries.
    if app.ui.action_studio_ui.doc != Some(doc_key) {
        app.ui.action_studio_ui.doc = Some(doc_key);
        app.ui.action_studio_ui.selection = Selection::default();
        app.ui.action_studio_ui.manual = false;
        app.ui.action_studio_ui.seen = 0;
        // Playback started from the Edit menu may be this document's.
        app.ui.action_studio_ui.playing.take_if(|playing| playing.document != doc_key);
    }
    let playing = app.ui.action_studio_ui.playing.is_some();
    let Some(active) = app.session.active() else { return };
    let recording_paused = active.action_studio.recording_paused;
    let group_links: Vec<(u64, Vec<u64>)> = active
        .action_studio
        .nodes
        .iter()
        .filter_map(|n| match n {
            LiveNode::Group(g) => Some((g.id, g.children.iter().map(|e| e.id).collect())),
            _ => None,
        })
        .collect();
    let group_ids: std::collections::HashSet<u64> = group_links.iter().map(|(id, _)| *id).collect();
    // Swatch colours resolve against this document; the rows own their strings, so the
    // borrow ends after layout without cloning the recorded command list.
    let rows = flatten(&active.action_studio, &active.doc, Amounts::new(app).as_ref());
    let mut selection = std::mem::take(&mut app.ui.action_studio_ui.selection);
    let mut manual = app.ui.action_studio_ui.manual;
    let mut seen = app.ui.action_studio_ui.seen;
    // Whenever a new entry is recorded, select it and scroll it into view. A selection
    // whose focus left the list (its entries deleted or reverted away) falls back to the
    // latest shown row.
    let max_id = rows.iter().map(|r| r.key).max().unwrap_or(0);
    let max_entry_id = rows.iter().filter(|r| r.entry()).map(|r| r.key).max().unwrap_or(0);
    let stale = selection.lead.is_some_and(|lead| !rows.iter().any(|r| r.key == lead));
    let reveal = (max_entry_id > seen).then_some(max_entry_id);
    if let Some(id) = reveal {
        selection = Selection::single(id);
        manual = false;
    } else if stale {
        selection = (max_id > 0).then_some(max_id).map_or_else(Selection::default, Selection::single);
        manual = false;
    }
    seen = seen.max(max_entry_id);
    // What the pass below starts from: anything different after it is the user's doing.
    let before_ids = ordered_selection(&rows, &selection);
    let before_lead = selection.lead;
    let mut acts: Vec<Act> = Vec::new();
    let mut pending: Vec<(&'static str, Value)> = Vec::new();
    let mut footer_pick = None;
    let mut menu_row = None;
    let mut rename_row = None;
    let picked = selection.lead;
    let selected = ordered_selection(&rows, &selection);
    let group_count = selected.iter().filter(|id| group_ids.contains(id)).count();
    let can_group = group_count > 0 || selected.len() - group_count >= 2;
    let live_ref = &active.action_studio;
    let any_type_paused = all_entries(live_ref).any(|e| e.pause_type);
    Stack::new()
        .fill()
        .footer(|ui, _| {
            let footer = FooterBar::actions([
                FooterAction::new(IconId::new("trash-2"), tl!("Clear Action Studio List")),
                FooterAction::new(IconId::new("x"), tl!("Delete Selected Entries")).enabled(!selected.is_empty()),
                FooterAction::new(IconId::new("save"), tl!("Save Selected as Action")).enabled(picked.is_some()),
                if recording_paused {
                    FooterAction::new(IconId::new("circle"), tl!("Resume Recording"))
                } else {
                    FooterAction::new(IconId::new("pause"), tl!("Pause Recording"))
                },
                FooterAction::new(IconId::new("lock"), tl!("Lock Selected Entries")).enabled(!selected.is_empty()),
                if group_count > 0 {
                    FooterAction::new(IconId::new("dc-ungroup"), tl!("Ungroup Selected")).enabled(can_group)
                } else {
                    FooterAction::new(IconId::new("link"), tl!("Group Selected")).enabled(can_group)
                },
                if playing {
                    FooterAction::new(IconId::new("square"), tl!("Stop Playback"))
                } else {
                    FooterAction::new(IconId::new("play"), tl!("Play Selected Entry or Group")).enabled(!selected.is_empty())
                },
            ])
            .show_footer(ui);
            if !ui.is_sizing_pass() {
                footer_pick = footer.picked;
            }
        })
        .show(ui, |ui, _| {
            if rows.is_empty() {
                Notice::new(
                    Tone::Neutral,
                    tl!("Action Studio records your actions. You can play, group, save and assign key to them.\nPress Record icon to start recording your actions."),
                )
                .lines([tl!("Warning! This is an experimental tool. Save all your files before using it!")])
                .layout(NoticeLayout::Centred)
                .show(ui);
            }
            // Fully locked rows can be played and renamed but not dragged.
            let drag_locked: std::collections::HashSet<u64> = rows.iter().filter(|r| r.lock == Lock::Full).map(|r| r.key).collect();
            let sizing = ui.is_sizing_pass();
            let mut row_rects: Vec<(u64, Rect)> = Vec::new();
            let row_acts: Rc<RefCell<Vec<Act>>> = Rc::new(RefCell::new(Vec::new()));
            let mut list = List::<u64>::new(tl!("Action Studio"))
                .id(ui.scope_id().with(("action-studio-rows", document)))
                .tree(true)
                // A child's name is cut before its indent narrows, so its icon stays clear of the
                // group's link in a narrow panel.
                .tree_leaves(TreeLeaves::NoDisclosure)
                .select(SelectMode::Multi)
                .command_click(true)
                .deletable(true)
                .row_menu()
                .rename(true)
                .can_drag(move |key: &u64| !drag_locked.contains(key))
                .reorder(ReorderRule::new().into_groups())
                .selection(Bind::bound(&mut selection))
                .sizing(Sizing::Fill);
            if let Some(id) = reveal {
                list = list.reveal(id);
            }
            let out = list.show_items(ui, &Rows { rows: &rows }, &mut |key, icx| {
                let row = &rows[icx.at];
                // Two steps in for a child: past the group's disclosure arrow and one level.
                let mut item = ListRow::new(row.name.clone()).depth(row.depth * 2).state(icx.row.clone()).striped(icx.at % 2 == 1);
                if row.group {
                    item = item.group(icx.row.open);
                }
                // Every row keeps the exact same icon slot so all icons and names align on one column.
                item = item.icon(
                    match (row.group, row.lock) {
                        (false, Lock::None) => IconId::new("dc-blank"),
                        (_, Lock::History) => IconId::new("lock-open"),
                        (_, Lock::Full) => IconId::new("lock"),
                        (true, Lock::None) => IconId::new("link"),
                    }
                    .into(),
                );
                if let Some(swatch) = row.swatch.as_ref() {
                    let row_key = *key;
                    let color = swatch.color;
                    let editable = row.lock != Lock::Full;
                    let row_acts = Rc::clone(&row_acts);
                    let well = choice::Swatch::new(row_control(tl!("Change Color…"), &row.name), Srgba::from(color))
                        .size(ControlSize::Sm)
                        .tooltip(tl!("Change Color…"))
                        .enabled(editable);
                    item = item.trailing_field(well, move |out| {
                        if out.clicked {
                            row_acts.borrow_mut().push(Act::ColorEdit(row_key));
                        }
                    });
                }
                if row.effect.is_some() {
                    let row_key = *key;
                    let editable = row.lock != Lock::Full;
                    let row_acts = Rc::clone(&row_acts);
                    let gear =
                        IconButton::new(IconId::new("settings")).label(row_control(tl!("Effect Settings…"), &row.name)).tooltip(tl!("Effect Settings…")).enabled(editable);
                    item = item.trailing_field(gear, move |out| {
                        if editable && out.clicks == 1 {
                            row_acts.borrow_mut().push(Act::EffectSettings(row_key));
                        }
                    });
                }
                if !row.detail.is_empty() {
                    item = item.detail(row.detail.clone()).detail_after();
                }
                // A long distance is cut where the row ends, so the tooltip has all of it.
                if row.measured {
                    item = item.tooltip(format!("{} {}", row.name, row.detail));
                }
                if !sizing {
                    row_rects.push((*key, icx.rect));
                }
                item
            });
            if ui.is_sizing_pass() {
                return;
            }
            if let Some(request) = out.menu.as_ref() {
                menu_row = Some(request.key);
            }
            for event in &out.events {
                match event {
                    CollectionEvent::Open(change) => {
                        pending.push(("actionStudio.setCollapsed", json!({ "id": change.key, "collapsed": !change.open })));
                    }
                    CollectionEvent::Rename(EditEvent::Commit { after, .. } | EditEvent::Set { after, .. }) => {
                        pending.push(("actionStudio.rename", json!({ "id": after.key, "name": after.name })));
                    }
                    CollectionEvent::Rename(_) => {}
                    CollectionEvent::Delete(keys) => {
                        for key in keys {
                            acts.push(Act::Delete(*key));
                        }
                    }
                    CollectionEvent::Activate(key) => acts.push(Act::Play(*key)),
                    CollectionEvent::Reorder(edit) => {
                        if let Some(mv) = edit.value() {
                            pending.extend(move_commands(live_ref, &rows, mv));
                        }
                    }
                    _ => {}
                }
            }
            // A changed selection is the user's doing; an emptied one hands back the default.
            let after_ids = ordered_selection(&rows, &selection);
            if after_ids.is_empty() {
                if !before_ids.is_empty() {
                    manual = false;
                }
            } else if after_ids != before_ids || selection.lead != before_lead {
                manual = true;
            }
            // A click on no row clears the selection, back to the default behaviour.
            if out.response.clicked()
                && let Some(pos) = out.response.interact_pointer_pos()
                && !row_rects.iter().any(|(_, rect)| rect.contains(pos))
            {
                selection = Selection::default();
                manual = false;
            }
            acts.extend(row_acts.borrow_mut().drain(..));
            if let Some(key) = menu_row {
                let row = rows.iter().find(|r| r.key == key);
                let locked = row.is_some_and(|r| r.lock == Lock::Full);
                let shown = Menu::context(tl!("Action Studio"), &out.response).show(ui, |ui, _| {
                    if MenuItem::new(tl!("Play")).show(ui).ran {
                        acts.push(Act::Play(key));
                    }
                    if MenuItem::new(tl!("Rename")).show(ui).ran {
                        rename_row = Some(key);
                    }
                    if MenuItem::new(tl!("Save as Action…")).show(ui).ran {
                        acts.push(Act::Save(key));
                    }
                    let _ = Menu::submenu_row(ui, tl!("Function Key"), |ui, _| {
                        if MenuItem::new(tl!("None")).show(ui).ran {
                            acts.push(Act::Hotkey(key, None));
                        }
                        for n in [9, 10, 11, 12] {
                            if MenuItem::new(format!("F{n}")).show(ui).ran {
                                acts.push(Act::Hotkey(key, Some(format!("F{n}"))));
                            }
                        }
                    });
                    let _ = Menu::submenu_row(ui, tl!("Lock"), |ui, _| {
                        for (label, value) in [(tl!("None"), Lock::None), (tl!("History"), Lock::History), (tl!("Full"), Lock::Full)] {
                            if MenuItem::new(label).show(ui).ran {
                                acts.push(Act::SetLock(key, value));
                            }
                        }
                    });
                    if let Some(row) = row {
                        pause_items(ui, row, any_type_paused, &mut acts);
                    }
                    if MenuItem::new(tl!("Delete")).enabled(!locked).show(ui).ran {
                        acts.push(Act::Delete(key));
                    }
                    if let Some(row) = rows.iter().find(|r| r.key == key) {
                        if let Some(swatch) = row.swatch.as_ref() {
                            if MenuItem::new(tl!("Copy Color Code")).show(ui).ran {
                                acts.push(Act::CopyColor(swatch.hex.clone()));
                            }
                            if !locked && MenuItem::new(tl!("Change Color…")).show(ui).ran {
                                acts.push(Act::ColorEdit(key));
                            }
                        }
                        if row.effect.is_some() && MenuItem::new(tl!("Effect Settings…")).enabled(!locked).show(ui).ran {
                            acts.push(Act::EffectSettings(key));
                        }
                    }
                });
                let _ = shown;
            }
            if let Some(key) = rename_row {
                request_rename(ui.ctx(), out.response.id, &key);
            }
            paint_group_links(ui, out.response.rect, &group_links, &row_rects);
        });
    for (command, params) in pending {
        if app.session.active().map(|st| (st.uid, st.reverts)) != Some(doc_key) {
            break;
        }
        let _ = app.run(command, params);
    }
    // Hotkeys play their entry or group while the panel is open and no dialog, text field or
    // Type tool takes the keys. Require unmodified function keys and stop at the first match so
    // shortcuts like Shift+F9 / Cmd+F9 never fire a hotkey and duplicates never double-run.
    if !ui.ctx().egui_wants_keyboard_input() && !app.dialog_has_keys() && !crate::shortcuts::text_has_keys(app, ui.ctx()) {
        let matched = app.session.active().filter(|st| (st.uid, st.reverts) == doc_key).and_then(|active| {
            for node in &active.action_studio.nodes {
                let keyed: Vec<(u64, &Option<String>)> = match node {
                    LiveNode::Entry(e) => vec![(e.id, &e.hotkey)],
                    LiveNode::Group(g) => std::iter::once((g.id, &g.hotkey)).chain(g.children.iter().map(|e| (e.id, &e.hotkey))).collect(),
                };
                for (id, hotkey) in keyed {
                    if let Some(hotkey) = hotkey
                        && let Some(key) = fkey(hotkey)
                        && ui.ctx().input(|i| {
                            i.modifiers.is_none()
                                && i.events.iter().any(|e| {
                                    matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers, .. } if *k == key && modifiers.is_none())
                                })
                        })
                    {
                        return Some((id, hotkey.clone()));
                    }
                }
            }
            None
        });
        if let Some((id, hotkey)) = matched
            && hotkey_conflict(app, &hotkey).is_none()
        {
            acts.push(Act::Play(id));
        }
    }
    match footer_pick {
        Some(0) => {
            let _ = app.run("actionStudio.clear", json!({}));
        }
        Some(1) => {
            delete_selected(app, &selected);
        }
        Some(2) => {
            if let Some(id) = picked {
                acts.push(Act::Save(id));
            }
        }
        Some(3) => {
            let _ = app.run("actionStudio.setRecording", json!({ "paused": !recording_paused }));
        }
        Some(4) => {
            lock_selected(app, &rows, &selected);
        }
        Some(5) => {
            group_or_ungroup(app, &selected, &mut selection);
        }
        Some(6) => {
            if playing {
                app.ui.action_studio_ui.playing = None;
            } else {
                play_all(app, &selected);
            }
        }
        _ => {}
    }
    // The footer may have regrouped the selection (grouping selects the new group),
    // so it is written back after the footer ran.
    app.ui.action_studio_ui.selection = selection;
    app.ui.action_studio_ui.manual = manual;
    app.ui.action_studio_ui.seen = seen;
    for act in acts {
        if app.session.active().map(|st| (st.uid, st.reverts)) != Some(doc_key) {
            break;
        }
        match act {
            Act::Play(id) => play(app, id),
            Act::Delete(id) => {
                let _ = app.run("actionStudio.delete", json!({ "id": id }));
            }
            Act::Hotkey(id, hotkey) => {
                if let Some(ref key) = hotkey
                    && let Some(msg) = hotkey_conflict(app, key)
                {
                    app.status(msg);
                    continue;
                }
                if let Err(e) = app.run("actionStudio.setHotkey", json!({ "id": id, "hotkey": hotkey })) {
                    app.status(e);
                }
            }
            Act::SetLock(id, lock) => {
                let name = match lock {
                    Lock::None => "none",
                    Lock::History => "history",
                    Lock::Full => "full",
                };
                set_lock(app, json!({ "id": id, "lock": name }));
            }
            Act::PauseType(id, paused) => pause_type(app, id, paused),
            Act::ResumeTypes => resume_types(app),
            Act::Save(id) => save_as_action(app, id),
            Act::CopyColor(hex) => {
                ui.ctx().copy_text(hex.clone());
                app.status(crate::i18n::fmt("Copied {code}", &[("code", &hex)]));
            }
            Act::ColorEdit(id) => open_color_editor(app, id),
            Act::EffectSettings(id) => {
                let open_target = app.session.active().and_then(|st| {
                    if entry_is_full_locked(&st.action_studio, id) {
                        return None;
                    }
                    let entry = st.action_studio.find_entry(id)?;
                    Some((entry.command.clone(), entry.params.clone()))
                });
                if let Some((command, params)) = open_target {
                    let result = if command == "object.vectorHalftone" {
                        crate::dialogs::halftone::open_for_action_studio(app, id, params)
                    } else if let Some(effect) = params.get("effect").or_else(|| params.get("id")).and_then(Value::as_str).map(str::to_owned) {
                        crate::dialogs::effect::open_for_action_studio(app, id, &effect, params)
                    } else {
                        Ok(Value::Null)
                    };
                    if let Err(e) = result {
                        app.status(e);
                    }
                }
            }
        }
    }
}

/// The commands a drag the list reported runs: into a group, onto an entry (grouping the
/// pair), or to a place at a level.
fn move_commands(live: &ActionStudio, rows: &[Row], mv: &craft::ui::contract::ReorderMove<u64>) -> Vec<(&'static str, Value)> {
    if mv.copy || mv.keys.is_empty() {
        return Vec::new();
    }
    // A dragged group moves as one: when its header and some of its children drag
    // together, the children's keys name no move of their own.
    let keys: Vec<u64> = mv
        .keys
        .iter()
        .copied()
        .filter(|key| {
            !mv.keys.iter().any(|head| *head != *key && live.find_group(*head).is_some_and(|group| group.children.iter().any(|e| e.id == *key)))
        })
        .collect();
    let mv = &craft::ui::contract::ReorderMove { keys, ..mv.clone() };
    let (target_parent, base_index) = match mv.parent {
        Some(parent) if live.find_group(parent).is_some() => (Some(parent), child_index_at(live, rows, mv, parent)),
        Some(target) => {
            return mv.keys.iter().map(|key| ("actionStudio.group", json!({ "id": key, "target": target }))).collect();
        }
        None => place_at(rows, mv),
    };
    // Anchor on the first non-dragged item at or after `base_index` in the target level so
    // moving multiple rows keeps their order in every direction (up, down, in, or out).
    let anchors = anchors_from(live, &mv.keys, target_parent, base_index);
    let mut sim = live.clone();
    let mut out = Vec::with_capacity(mv.keys.len());
    for &key in &mv.keys {
        let index = match target_parent {
            None => {
                let len = sim.nodes.iter().filter(|n| n.id() != key).count();
                anchors.iter().find_map(|a| sim.nodes.iter().filter(|n| n.id() != key).position(|n| n.id() == *a)).unwrap_or(len)
            }
            Some(group_id) => sim.find_group(group_id).map_or(0, |g| {
                let len = g.children.iter().filter(|e| e.id != key).count();
                anchors.iter().find_map(|a| g.children.iter().filter(|e| e.id != key).position(|e| e.id == *a)).unwrap_or(len)
            }),
        };
        if sim.move_to(key, target_parent, index) {
            out.push(("actionStudio.move", json!({ "id": key, "parent": target_parent, "index": index })));
        }
    }
    out
}

/// The items a drop can go in front of, nearest first: those from `base_index` on that stay. A
/// group that loses its entries to the drag can go away, so its entries and the next items follow it.
fn anchors_from(live: &ActionStudio, dragged: &[u64], parent: Option<u64>, base_index: usize) -> Vec<u64> {
    let stays = |id: &u64| !dragged.contains(id);
    match parent.map(|id| live.find_group(id)) {
        None => {
            let with_entries = |node: &LiveNode| match node {
                LiveNode::Entry(e) => vec![e.id],
                LiveNode::Group(g) => std::iter::once(g.id).chain(g.children.iter().map(|e| e.id)).collect(),
            };
            live.nodes.iter().filter(|n| stays(&n.id())).skip(base_index).flat_map(with_entries).filter(stays).collect()
        }
        Some(group) => group.map_or_else(Vec::new, |g| g.children.iter().map(|e| e.id).filter(stays).skip(base_index).collect()),
    }
}

/// The child index in group `parent` that a drop at `mv.to` (a display position in the order
/// without the dragged rows) names. Dropping into a collapsed group appends to its children.
fn child_index_at(live: &ActionStudio, rows: &[Row], mv: &craft::ui::contract::ReorderMove<u64>, parent: u64) -> usize {
    if let Some(group) = live.find_group(parent)
        && group.collapsed
    {
        return group.children.len();
    }
    let dragged: Vec<u64> = mv.keys.clone();
    let mut index = 0;
    let mut in_group = false;
    let mut position = 0;
    for row in rows {
        if dragged.contains(&row.key) {
            continue;
        }
        if position >= mv.to {
            break;
        }
        position += 1;
        if row.group {
            in_group = row.key == parent;
        } else if in_group && row.depth == 1 {
            index += 1;
        }
    }
    index
}

/// The (parent group, index at that level) a drop at the top level names.
fn place_at(rows: &[Row], mv: &craft::ui::contract::ReorderMove<u64>) -> (Option<u64>, usize) {
    let dragged: Vec<u64> = mv.keys.clone();
    let remaining: Vec<&Row> = rows.iter().filter(|r| !dragged.contains(&r.key)).collect();
    let at = mv.to.min(remaining.len());
    // Walk to the landing place: `top` counts the top-level rows before it, and `group` with
    // `child` counts the children of the group the landing row sits among, if any.
    let (mut top, mut group, mut child) = (0, None, 0);
    for row in &remaining[..at] {
        if row.depth == 0 {
            top += 1;
            group = if row.group { Some(row.key) } else { None };
            child = 0;
        } else {
            child += 1;
        }
    }
    if at < remaining.len()
        && remaining[at].depth == 1
        && let Some(group) = group
    {
        return (Some(group), child);
    }
    (None, top)
}

/// The selected rows' ids in list order, without the children of a selected group
/// (the group's play already runs them).
fn ordered_selection(rows: &[Row], selection: &Selection<u64>) -> Vec<u64> {
    let mut out = Vec::new();
    let mut skip_below: Option<usize> = None;
    for row in rows {
        if let Some(depth) = skip_below {
            if row.depth > depth {
                continue;
            }
            skip_below = None;
        }
        if selection.contains(&row.key) {
            out.push(row.key);
            if row.group {
                skip_below = Some(row.depth);
            }
        }
    }
    out
}

/// Whether entry `id` has a full lock. In a locked group, an entry unlocked on its own has none.
fn entry_is_full_locked(live: &ActionStudio, id: u64) -> bool {
    live.find_entry(id).is_some_and(|e| e.lock == Lock::Full)
}

/// Play an entry or a group from the panel, which shows an error in the status bar.
fn play(app: &mut VectorcraftApp, id: u64) {
    if let Err(e) = play_item(app, id) {
        app.status(e);
    }
}

/// Play an entry or a group: at once with Accelerated, stepped with the other speeds. Edit › Recorded Operations and
/// the panel both play through it.
fn play_item(app: &mut VectorcraftApp, id: u64) -> Result<Value, String> {
    if still_playing(app) {
        return Err(STILL_PLAYING.into());
    }
    let entries: Vec<u64> = app.session.active().map_or_else(Vec::new, |st| {
        let live = &st.action_studio;
        match live.find_group(id) {
            Some(group) => group.children.iter().map(|e| e.id).collect(),
            None => live.find_entry(id).map(|e| e.id).into_iter().collect(),
        }
    });
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    match (app.ui.action_playback.speed, document) {
        (PlaybackSpeed::Step | PlaybackSpeed::Pause, Some(document)) if !entries.is_empty() => {
            app.ui.action_studio_ui.playing = Some(LivePlaying { document, entries, next: 0, due: 0.0, pause_pending: false });
            Ok(Value::Null)
        }
        // The command says what is wrong with an id that names nothing to play.
        _ => {
            let result = app.run("actionStudio.play", json!({ "id": id }))?;
            queue_played(app, entries.len());
            Ok(result)
        }
    }
}

/// Whether a stepped playback has entries left to play.
pub(crate) fn still_playing(app: &VectorcraftApp) -> bool {
    app.ui.action_studio_ui.playing.is_some()
}

/// Play an entry or group from the Edit menu when its first step can run and playback is idle.
fn play_from_menu(app: &mut VectorcraftApp, id: u64) -> Result<Value, String> {
    if still_playing(app) {
        return Err(STILL_PLAYING.into());
    }
    if let Some(why) = vectorcraft_engine::cmd::actionstudio::play_off_reason(&app.session, id) {
        return Err(why);
    }
    play_item(app, id)
}

/// The command of Edit › Replay, which plays [`replay_target`].
pub const REPLAY: &str = "ui.actionStudio.replay";
/// The command of a row of Edit › Recorded Operations: plays the entry or group `{id}`.
pub(crate) const PLAY_ENTRY: &str = "ui.actionStudio.playEntry";
/// The command of the Edit menu's Pause Recording and Resume Recording, whose label says what it does now.
pub const TOGGLE_RECORDING: &str = "ui.actionStudio.toggleRecording";
/// The command of the panel menu's Pause Recording, which has a check while recording is paused.
const PAUSE_RECORDING: &str = "ui.actionStudio.pauseRecording";
/// The command that opens the History Limit dialog.
pub const LIMIT: &str = "ui.actionStudio.limit";
/// The command that shows this panel.
pub const OPEN_PANEL: &str = "ui.actionStudio.openPanel";
/// What Edit › Recorded Operations says while the list is empty, and why Replay is dimmed then.
pub(crate) const NOTHING_RECORDED: &str = tl_later!("No recorded operations");
/// Why the Edit menu's rows are dimmed while a stepped playback runs.
pub(crate) const STILL_PLAYING: &str = tl_later!("Action Studio is still playing recorded operations");

/// The ids of the rows the panel shows for `live`, each with whether it is an entry.
fn shown_ids(live: &ActionStudio) -> impl Iterator<Item = (u64, bool)> {
    live.nodes.iter().flat_map(|node| {
        let children = match node {
            LiveNode::Group(g) if !g.collapsed => g.children.as_slice(),
            _ => &[],
        };
        std::iter::once((node.id(), matches!(node, LiveNode::Entry(_)))).chain(children.iter().map(|e| (e.id, true)))
    })
}

/// The entry or group that Edit › Replay plays: the one selected in the panel while the panel shows, else the entry
/// recorded last. An entry recorded since the panel was drawn counts as selected, as the panel selects it.
pub(crate) fn replay_target(app: &VectorcraftApp) -> Option<u64> {
    let st = app.session.active()?;
    let (panel, live) = (&app.ui.action_studio_ui, &st.action_studio);
    let selected = panel.selection.lead.filter(|lead| {
        crate::panel_docking::panel_body_shown(app, ID)
            && panel.doc == Some((st.uid, st.reverts))
            && shown_ids(live).all(|(id, entry)| !entry || id <= panel.seen)
            && shown_ids(live).any(|(id, _)| id == *lead)
    });
    selected.or_else(|| live.newest_entry().map(|e| e.id))
}

/// The name the panel shows for the entry or group that Edit › Replay plays.
pub(crate) fn replayed_name(app: &VectorcraftApp) -> Option<String> {
    let (st, id) = (app.session.active()?, replay_target(app)?);
    match st.action_studio.find_group(id) {
        Some(group) => Some(group.name.clone()),
        None => st.action_studio.find_entry(id).map(|e| entry_name(e, &st.doc, Amounts::new(app).as_ref())),
    }
}

/// The name of an entry's row with how much a transform changes, and without the rest of the bracketed detail. A fill or
/// stroke of none keeps its detail, which says which of the two it is, and a renamed entry keeps its [`descriptor`].
fn entry_name(e: &LiveEntry, doc: &Document, amounts: Option<&Amounts<'_>>) -> String {
    let (name, detail) = entry_parts(entry_display_name(&e.name, &e.command), &e.command, &e.params, doc, &None, Lock::None, false);
    let (name, amount) = with_amount(name, e, amounts);
    let kept = if is_renamed(&e.name, &e.command) {
        descriptor(&e.command, &e.params, doc).map(|kind| format!("[{kind}]"))
    } else {
        (matches!(e.command.as_str(), "paint.setFill" | "paint.setStroke") && !detail.is_empty()).then_some(detail)
    };
    std::iter::once(name).chain(amount).chain(kept).collect::<Vec<_>>().join(" ")
}

/// The rows of the active document's list, in the panel's order: each one's id, the name the panel shows for it, and
/// whether it is in a group. A collapsed group's entries have no row.
pub(crate) fn shown_rows(app: &VectorcraftApp) -> Vec<(u64, String, bool)> {
    let Some(st) = app.session.active() else { return Vec::new() };
    let live = &st.action_studio;
    let amounts = Amounts::new(app);
    let name = |e: &LiveEntry| entry_name(e, &st.doc, amounts.as_ref());
    let mut rows = Vec::with_capacity(live.nodes.len());
    for node in &live.nodes {
        match node {
            LiveNode::Entry(e) => rows.push((e.id, name(e), false)),
            LiveNode::Group(g) => {
                rows.push((g.id, g.name.clone(), false));
                if !g.collapsed {
                    rows.extend(g.children.iter().map(|e| (e.id, name(e), true)));
                }
            }
        }
    }
    rows
}

/// Why Edit › Replay can't run now: a playback still runs, nothing is recorded, or the entry it plays needs a selection
/// ([`vectorcraft_engine::cmd::actionstudio::play_off_reason`]).
pub(crate) fn replay_off_reason(app: &VectorcraftApp) -> Option<String> {
    match replay_target(app) {
        _ if still_playing(app) => Some(STILL_PLAYING.into()),
        Some(id) => vectorcraft_engine::cmd::actionstudio::play_off_reason(&app.session, id),
        None => Some(NOTHING_RECORDED.into()),
    }
}

/// What the Edit menu's rows read from the panel and the list, for the key that decides when the menus are read again.
pub(crate) fn menu_key(app: &VectorcraftApp) -> impl std::hash::Hash {
    let panel = &app.ui.action_studio_ui;
    let list = app.session.active().map(|st| (st.action_studio.revision(), st.action_studio.recording_paused));
    let shown = crate::panel_docking::panel_body_shown(app, ID);
    (list, panel.doc, panel.selection.lead, panel.seen, shown, still_playing(app), amounts_key(app))
}

/// Delete every selected entry or group in list order; locked ones stay behind.
fn delete_selected(app: &mut VectorcraftApp, ids: &[u64]) {
    let existing: Vec<u64> = match app.session.active() {
        Some(st) => {
            ids.iter().copied().filter(|id| st.action_studio.find_entry(*id).is_some() || st.action_studio.find_group(*id).is_some()).collect()
        }
        None => return,
    };
    let mut kept = false;
    for id in existing {
        match app.run("actionStudio.delete", json!({ "id": id })) {
            Ok(out) => kept = kept || !out["deleted"].as_bool().unwrap_or(true),
            Err(e) => {
                app.status(e);
                return;
            }
        }
    }
    if kept {
        app.status("Locked items stay in the list");
    }
}

/// Lock or unlock the whole selection together: if anything selected is unlocked,
/// lock everything, otherwise unlock everything. Groups carry their children along.
fn lock_selected(app: &mut VectorcraftApp, rows: &[Row], ids: &[u64]) {
    let any_unlocked = ids.iter().any(|id| rows.iter().find(|r| r.key == *id).is_some_and(|r| r.lock == Lock::None));
    let lock = if any_unlocked { "full" } else { "none" };
    if ids.is_empty() {
        return;
    }
    set_lock(app, json!({ "items": ids, "lock": lock }));
}

/// Runs `actionStudio.setLock` and queues a live region announcement when unlocking made the
/// history limit remove entries.
fn set_lock(app: &mut VectorcraftApp, params: Value) {
    let before = entry_count(app);
    if let Err(e) = app.run("actionStudio.setLock", params) {
        app.status(e);
        return;
    }
    if let Some(notice) = history_removal_notice(before, entry_count(app)) {
        app.ui.action_studio_ui.notice = Some(notice);
    }
}

fn entry_count(app: &VectorcraftApp) -> usize {
    app.session.active().map_or(0, |st| st.action_studio.entry_count())
}

fn history_removal_notice(before: usize, after: usize) -> Option<String> {
    let removed = before.saturating_sub(after);
    (removed > 0).then(|| crate::i18n::fmt(tl!("Entries removed by the history limit: {n}"), &[("n", &removed.to_string())]))
}

/// Group the selected entries, or ungroup the selected groups: whichever fits.
fn group_or_ungroup(app: &mut VectorcraftApp, selected: &[u64], selection: &mut Selection<u64>) {
    let (groups, entries): (Vec<u64>, Vec<u64>) = match app.session.active() {
        Some(st) => (
            selected.iter().copied().filter(|id| st.action_studio.find_group(*id).is_some()).collect(),
            selected.iter().copied().filter(|id| st.action_studio.find_entry(*id).is_some()).collect(),
        ),
        None => return,
    };
    if !groups.is_empty() {
        ungroup_groups(app, &groups);
        return;
    }
    if entries.len() < 2 {
        app.status("Select two or more entries to group");
        return;
    }
    let out = match app.run("actionStudio.group", json!({ "id": entries[1], "target": entries[0] })) {
        Ok(out) => out,
        Err(e) => {
            app.status(e);
            return;
        }
    };
    let Some(group) = out["group"].as_u64() else {
        app.status("Locked entries stay out of groups");
        return;
    };
    for (offset, id) in entries[2..].iter().enumerate() {
        if app.run("actionStudio.move", json!({ "id": id, "parent": group, "index": 2 + offset })).is_err() {
            break;
        }
    }
    *selection = Selection::single(group);
}

/// Move every child of each selected group back to the top level, in place, so the
/// groups disband. Groups protected by a full lock (or holding a full-locked child) stay grouped.
fn ungroup_groups(app: &mut VectorcraftApp, groups: &[u64]) {
    for id in groups {
        let Some((locked, at, children)) = app.session.active().and_then(|st| {
            let live = &st.action_studio;
            let group = live.find_group(*id)?;
            let locked = group.lock == Lock::Full || group.children.iter().any(|e| e.lock == Lock::Full);
            let at = live.nodes.iter().position(|n| n.id() == *id)?;
            let children: Vec<u64> = group.children.iter().rev().map(|e| e.id).collect();
            Some((locked, at, children))
        }) else {
            continue;
        };
        if locked {
            app.status("Locked groups stay grouped");
            continue;
        }
        for child_id in children {
            if app.run("actionStudio.move", json!({ "id": child_id, "index": at })).is_err() {
                break;
            }
        }
    }
}

/// Play the selected entries and groups one by one in list order: each at once with
/// Accelerated, their steps queued back to back with the other speeds.
fn play_all(app: &mut VectorcraftApp, ids: &[u64]) {
    if still_playing(app) {
        app.status(STILL_PLAYING);
        return;
    }
    let Some(items): Option<Vec<(u64, Vec<u64>)>> = app.session.active().map(|st| {
        let live = &st.action_studio;
        ids.iter()
            .filter_map(|&id| {
                if live.find_entry(id).is_some() {
                    Some((id, vec![id]))
                } else {
                    let group = live.find_group(id)?;
                    Some((id, group.children.iter().map(|e| e.id).collect()))
                }
            })
            .collect()
    }) else {
        return;
    };
    match app.ui.action_playback.speed {
        PlaybackSpeed::Accelerated => {
            let doc_key = app.session.active().map(|st| (st.uid, st.reverts));
            let mut played = 0usize;
            for (id, entries) in items {
                if app.session.active().map(|st| (st.uid, st.reverts)) != doc_key {
                    break;
                }
                match app.run("actionStudio.play", json!({ "id": id })) {
                    Ok(_) => played += entries.len(),
                    Err(e) => {
                        app.status(e);
                        break;
                    }
                }
            }
            queue_played(app, played);
        }
        _ => {
            let entries: Vec<u64> = items.into_iter().flat_map(|(_, children)| children).collect();
            if entries.is_empty() {
                return;
            }
            let Some(document) = app.session.active().map(|st| (st.uid, st.reverts)) else { return };
            app.ui.action_studio_ui.playing = Some(LivePlaying { document, entries, next: 0, due: 0.0, pause_pending: false });
        }
    }
}

/// Run the next stepped entry when its time comes, and ask for the frame it is due in:
/// driven from the app's frame loop so playback finishes (or cancels on doc switch) even
/// while the Action Studio panel is hidden.
pub(crate) fn advance_playback(app: &mut VectorcraftApp, ctx: &egui::Context, now: f64) {
    // The panel was not drawn in the frame in which the playback ended.
    if let Some(count) = app.ui.action_studio_ui.played.take() {
        announce(ctx, played_text(count), Politeness::Polite);
    }
    let Some(mut playing) = app.ui.action_studio_ui.playing.take() else { return };
    // The steps name entries of one document version; switch or revert and playback stops.
    if app.session.active().map(|st| (st.uid, st.reverts)) != Some(playing.document) {
        return;
    }
    if playing.next >= playing.entries.len() {
        return;
    }
    let pause = match app.ui.action_playback.speed {
        PlaybackSpeed::Pause => f64::from(app.ui.action_playback.seconds),
        _ => 0.0,
    };
    // The pause after a step starts in this frame, the frame after that step ran, so a
    // step that took longer than the pause does not shorten it.
    if playing.pause_pending {
        playing.pause_pending = false;
        playing.due = now + pause;
        if pause > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(pause));
        }
        app.ui.action_studio_ui.playing = Some(playing);
        return;
    }
    if now < playing.due {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(playing.due - now));
        app.ui.action_studio_ui.playing = Some(playing);
        return;
    }
    let id = playing.entries[playing.next];
    playing.next += 1;
    // An entry can write a file at its recorded path: a name that an open dialog holds stays noted as free.
    let played = vectorcraft_engine::cmd::fileio::NewNames::apart(|| app.run("actionStudio.play", json!({ "id": id })));
    if let Err(e) = played {
        app.status(e);
        queue_played(app, playing.next - 1);
        return;
    }
    if playing.next < playing.entries.len() {
        playing.pause_pending = pause > 0.0;
        ctx.request_repaint();
        app.ui.action_studio_ui.playing = Some(playing);
    } else {
        queue_played(app, playing.entries.len());
    }
}

/// Save an entry or a group as a regular action in the Actions panel's current set: one
/// `command.batch` step holding the entry's flattened steps, so the action plays them with
/// the same per-step execution options Action Studio playback uses.
fn save_as_action(app: &mut VectorcraftApp, id: u64) {
    let out = match app.run("actionStudio.steps", json!({ "id": id })) {
        Ok(out) => out,
        Err(e) => return app.status(e),
    };
    let name = out["name"].as_str().unwrap_or("Action Studio").to_string();
    let steps: Vec<Value> = out["steps"].as_array().cloned().unwrap_or_default();
    if steps.is_empty() {
        return app.status("Nothing to save: the entry has no steps.");
    }
    let name = app.ui.actions.unique_name(&name);
    let batch = craft::automation::actions::ActionStep::new("command.batch", json!({ "label": name, "commands": steps }));
    let mut action = craft::automation::actions::Action::new(name.clone(), vec![batch]);
    // Into the current set while it lasts, as New Action saves, else the first set.
    let sets = app.ui.actions.sets();
    action.set = app
        .ui
        .action_set
        .as_deref()
        .filter(|current| sets.iter().any(|s| s == current))
        .map(str::to_owned)
        .or_else(|| sets.first().map(|s| s.to_string()));
    if let Err(e) = app.ui.actions.push(action) {
        app.status(e.to_string());
    }
}

/// Check whether `hotkey` is already used by an Action's function key or the live keymap.
fn hotkey_conflict(app: &VectorcraftApp, hotkey: &str) -> Option<String> {
    let chord = craft::keymap::Chord::parse(hotkey).ok()?;
    for (name, action_chord) in crate::panels::actions::function_keys(&app.ui.actions) {
        if action_chord == chord {
            return Some(crate::i18n::fmt(tl!("{key} is already assigned to action {name}"), &[("key", hotkey), ("name", &name)]));
        }
    }
    if let Some(keymap) = app.ui_ctx.as_ref().and_then(craft::ui::runtime::commands::keymap) {
        for def in keymap.catalog() {
            if keymap.bindings(&def.command).iter().any(|b| b.trigger.single_chord() == Some(chord)) {
                return Some(crate::i18n::fmt(tl!("{key} is already assigned to {name}"), &[("key", hotkey), ("name", &def.label)]));
            }
        }
    }
    None
}

/// The egui key an eligible stored hotkey name (`F9`..=`F12`) names.
fn fkey(name: &str) -> Option<egui::Key> {
    if !ActionStudio::is_allowed_hotkey(name) {
        return None;
    }
    use egui::Key::*;
    Some(match name {
        "F9" => F9,
        "F10" => F10,
        "F11" => F11,
        "F12" => F12,
        _ => return None,
    })
}

/// The panel menu's rows (the settings hamburger).
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![
        PanelRow::Command(CommandRef::new("ui.actionStudio.playbackOptions")),
        PanelRow::Command(CommandRef::new(LIMIT)),
        PanelRow::Separator,
        PanelRow::Command(CommandRef::new(PAUSE_RECORDING)),
        PanelRow::Command(CommandRef::new("ui.actionStudio.recordOnStart")),
        PanelRow::Command(CommandRef::new("ui.actionStudio.playSelected")),
    ]
}

/// The titles and enabled states of [`menu_rows`].
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let state = |title: &'static str, enabled: bool| CommandState::new().title(title).enabled(enabled);
    let live = app.session.active().map(|st| &st.action_studio);
    states.set(CommandRef::new("ui.actionStudio.playbackOptions"), state(tl!("Playback Options…"), true));
    // Edit › Recorded Operations has this row too, which is off while the Home screen covers the document.
    states.set(CommandRef::new(LIMIT), state(tl!("History Limit…"), crate::menus::shown_document(app).is_some()));
    states.set(CommandRef::new(PAUSE_RECORDING), state(tl!("Pause Recording"), live.is_some()).checked(live.is_some_and(|l| l.recording_paused)));
    states.set(
        CommandRef::new("ui.actionStudio.recordOnStart"),
        state(tl!("Record on Start"), true).checked(app.session.prefs.action_studio_auto_record),
    );
    states.set(
        CommandRef::new("ui.actionStudio.playSelected"),
        state(tl!("Play Selected Entry or Group"), app.ui.action_studio_ui.selection.lead.is_some() && !still_playing(app)),
    );
}

/// Shows this panel, and expands its group when the group is minimized to its title bar.
fn open_panel(app: &mut VectorcraftApp) -> Result<Value, String> {
    let shown = crate::panel_docking::reveal_panel(app, ID)?;
    if crate::panel_docking::group_minimized(crate::panel_docking::layout_of(&app.ui), ID) {
        app.run("window.panel.minimize", json!({ "panel": ID, "minimized": false }))?;
    }
    Ok(shown)
}

/// Runs the panel menu's own rows and the rows of the Edit menu; `None` for an id that is not one of them.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let keys: Option<&[&str]> = match id {
        REPLAY | TOGGLE_RECORDING | LIMIT | OPEN_PANEL => Some(&[]),
        PLAY_ENTRY => Some(&["id"]),
        _ => None,
    };
    if let Some(Err(why)) = keys.map(|keys| crate::menus::only_params(params, keys)) {
        return Some(Err(why));
    }
    match id {
        REPLAY => {
            if let Some(why) = replay_off_reason(app) {
                return Some(Err(why));
            }
            Some(replay_target(app).ok_or_else(|| NOTHING_RECORDED.to_string()).and_then(|target| play_item(app, target)))
        }
        PLAY_ENTRY => Some(match params.get("id").and_then(Value::as_u64) {
            Some(entry) => play_from_menu(app, entry),
            None => Err(format!("{PLAY_ENTRY}: `id` must be the id of an entry or a group")),
        }),
        OPEN_PANEL => Some(open_panel(app)),
        "ui.actionStudio.playbackOptions" => {
            crate::dialogs::action_playback::open(app);
            Some(Ok(Value::Null))
        }
        LIMIT => {
            Some(vectorcraft_engine::cmd::has_doc(&app.session).and_then(|()| crate::dialogs::action_studio_limit::open(app)).map(|()| Value::Null))
        }
        PAUSE_RECORDING | TOGGLE_RECORDING => {
            let on = app.session.active().is_some_and(|st| st.action_studio.recording_paused);
            Some(app.run("actionStudio.setRecording", json!({ "paused": !on })))
        }
        "ui.actionStudio.recordOnStart" => {
            let on = app.session.prefs.action_studio_auto_record;
            Some(app.run("prefs.set", json!({ "key": "actionStudioAutoRecord", "value": !on })))
        }
        "ui.actionStudio.playSelected" => {
            if still_playing(app) {
                return Some(Err(STILL_PLAYING.into()));
            }
            let selected = {
                let active = app.session.active()?;
                // The selection belongs to its document (see `show`); another document's
                // selection plays nothing here.
                if app.ui.action_studio_ui.doc != Some((active.uid, active.reverts)) {
                    return Some(Ok(Value::Null));
                }
                let rows = flatten(&active.action_studio, &active.doc, None);
                ordered_selection(&rows, &app.ui.action_studio_ui.selection)
            };
            play_all(app, &selected);
            Some(Ok(Value::Null))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogs::color_picker::open_picker;
    use crate::tests::panel_harness::{Panel, previews_of};
    use craft::behavior::Mixed;
    use craft::ui::contract::Role;
    use vectorcraft_color::Color;
    use vectorcraft_engine::Session;

    fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
        app.session.execute(id, &p).unwrap()
    }

    fn entries(app: &VectorcraftApp) -> usize {
        app.session.active().map_or(0, |st| st.action_studio.entry_count())
    }

    #[test]
    fn the_panel_lists_recorded_commands_and_plays_the_selection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(panel.shows("Rectangle"), "the recorded step is listed by its command's name");
        panel.click("Rectangle");
        panel.click("Play Selected Entry or Group");
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 2, "playing the entry drew the rectangle again");
    }

    #[test]
    fn playing_several_selected_entries_runs_each_one() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        {
            let mut app = panel.app();
            let ids: Vec<u64> = app
                .session
                .active()
                .unwrap()
                .action_studio
                .nodes
                .iter()
                .filter_map(|n| match n {
                    LiveNode::Entry(e) if e.command == "shape.rectangle" => Some(e.id),
                    _ => None,
                })
                .collect();
            assert_eq!(ids.len(), 2);
            let lead = ids.last().copied();
            app.ui.action_studio_ui.selection = Selection::new(ids, lead, None);
        }
        panel.click("Play Selected Entry or Group");
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 4, "each selected entry played once");
    }

    #[test]
    fn saving_an_entry_as_an_action_keeps_it_as_one_batch_step() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        crate::panels::actions::tests_support::push_set(&mut app, "Test", Vec::new());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let live = run(&mut app, "actionStudio.list", json!({}));
        let entry = live["actionStudio"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["command"] == "shape.rectangle")
            .and_then(|n| n["id"].as_u64())
            .unwrap();
        save_as_action(&mut app, entry);
        let saved = app.ui.actions.actions().iter().find(|a| a.name.starts_with("Rectangle")).expect("the saved action");
        assert_eq!(saved.steps.len(), 1, "the entry is one batch step, not one step per command");
        let step = &saved.steps[0];
        assert_eq!(step.command, "command.batch");
        let inner = step.params["commands"].as_array().expect("the batch step holds the entry's steps");
        assert_eq!(inner.len(), 1);
        assert_eq!(inner[0]["command"], "shape.rectangle");
    }

    #[test]
    fn pausing_recording_in_the_footer_stops_new_entries() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        {
            let mut app = panel.app();
            assert!(app.session.active().unwrap().action_studio.recording_paused, "recording starts paused");
            run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        assert_eq!(entries(&panel.app()), 0, "nothing was recorded while paused");
        panel.click("Resume Recording");
        {
            let mut app = panel.app();
            assert!(!app.session.active().unwrap().action_studio.recording_paused);
            run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        assert_eq!(entries(&panel.app()), 1, "resuming records again");
        panel.click("Pause Recording");
        {
            let mut app = panel.app();
            assert!(app.session.active().unwrap().action_studio.recording_paused);
            run(&mut app, "shape.rectangle", json!({ "x": 160, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        assert_eq!(entries(&panel.app()), 1, "nothing was recorded while paused");
    }

    #[allow(clippy::field_reassign_with_default)] // private bookkeeping fields prevent struct literal outside vectorcraft-doc
    fn recording_live() -> ActionStudio {
        let mut live = ActionStudio::default();
        live.recording_paused = false;
        live
    }

    #[test]
    fn dropping_into_a_collapsed_group_appends_to_its_children() {
        let mut live = recording_live();
        let a = live.record("a".into(), "a".into(), json!({})).unwrap();
        let b = live.record("b".into(), "b".into(), json!({})).unwrap();
        let c = live.record("c".into(), "c".into(), json!({})).unwrap();
        let group = live.group_onto(b, a).unwrap();
        assert!(live.set_collapsed(group, true));
        let rows = flatten(&live, &Document::new(200.0, 200.0), None);
        let mv = craft::ui::contract::ReorderMove { key: c, keys: vec![c], parent: Some(group), to: 0, copy: false };
        assert_eq!(child_index_at(&live, &rows, &mv, group), 2);
    }

    #[test]
    fn modified_function_key_does_not_fire_action_studio_hotkey() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let entry = app
            .session
            .active()
            .unwrap()
            .action_studio
            .nodes
            .iter()
            .find(|n| matches!(n, LiveNode::Entry(e) if e.command == "shape.rectangle"))
            .unwrap()
            .id();
        run(&mut app, "actionStudio.setHotkey", json!({ "id": entry, "hotkey": "F9" }));
        let mut panel = Panel::new(app, show);
        let key = |pressed, modifiers| egui::Event::Key { key: egui::Key::F9, physical_key: None, pressed, repeat: false, modifiers };
        panel.frame_with(vec![key(true, egui::Modifiers::SHIFT), key(false, egui::Modifiers::SHIFT)]);
        {
            let mut app = panel.app();
            run(&mut app, "select.all", json!({}));
            assert_eq!(app.session.active().unwrap().selection.len(), 1, "Shift+F9 event modifiers must not fire an F9 hotkey");
        }
        panel.frame_with(vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            key(true, egui::Modifiers::SHIFT),
            key(false, egui::Modifiers::SHIFT),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ]);
        {
            let mut app = panel.app();
            run(&mut app, "select.all", json!({}));
            assert_eq!(app.session.active().unwrap().selection.len(), 1, "Shift+F9 must not fire an F9 hotkey");
        }
        panel.frame_with(vec![key(true, egui::Modifiers::NONE), key(false, egui::Modifiers::NONE)]);
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 2, "unmodified F9 fires its hotkey");
    }

    #[test]
    fn transform_kinds_lead_unless_the_entry_is_renamed() {
        let doc = Document::new(200.0, 200.0);
        let bare: Option<String> = None;
        let parts =
            |name: &str, matrix: &[f64; 6]| entry_parts(name, "object.transform", &json!({ "matrix": matrix }), &doc, &bare, Lock::None, false);
        let row = |matrix: &[f64; 6]| parts("Transform", matrix);
        let shear = [1.0, 0.0, 0.5, 1.0, 0.0, 0.0];
        let (name, detail) = row(&shear);
        assert_eq!(name, "Shear", "an axis shear leads with its kind");
        assert!(detail.contains("Transform"), "the command follows in brackets: {detail}");
        let (name, detail) = parts("Transform…", &shear);
        assert_eq!(name, "Transform…");
        assert_eq!(detail, "[Shear]");
        let (name, _) = row(&[-1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        assert_eq!(name, "Reflect", "a mirrored scale is a reflection, not a scale");
        let (name, _) = row(&[0.0, 2.0, -2.0, 0.0, 0.0, 0.0]);
        assert!(name.contains("Rotate") && name.contains("Scale"), "a scaled rotation names both: {name}");
        let (name, _) = row(&[1.5, 0.5, 0.5, 1.5, 0.0, 0.0]);
        assert_eq!(name, "Scale", "a scale about a rotated frame is still a scale");
        let (name, detail) = row(&[1.0, 0.5, -0.3, 1.0, 0.0, 0.0]);
        assert_eq!(name, "Transform", "a combined matrix no kind names stays a bare transform");
        assert!(detail.is_empty(), "and it shows no brackets: {detail}");
    }

    /// A move's distance follows its name on the row, in the unit the document has when it is drawn. A renamed entry
    /// keeps its name. In a narrow panel the distance is cut inside the row, and the accessible name and the tooltip have
    /// all of it.
    #[test]
    fn a_move_row_shows_its_distance_after_its_name() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let ctx = crate::testing::window_context();
        let mut app = crate::testing::windowed_in(VectorcraftApp::new(Session::new(), Default::default()), &ctx);
        crate::testing::set_number_region(&mut app, &ctx, "en-US");
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "object.move", json!({ "dx": -72, "dy": 1080.5 }));
        run(&mut app, "object.transform", json!({ "matrix": [1, 0, 0, 1, 72, 0], "copy": true }));
        let [moved, dragged] = ["object.move", "object.transform"].map(|command| entry_ids(&app, command)[0]);
        let mut panel = Panel::new(app, show);
        panel.room(egui::vec2(420.0, 400.0));
        panel.frame();
        assert_eq!(panel.painted("Move").len(), 2, "both rows lead with the kind: {:?}", panel.texts());
        assert_eq!(panel.painted("X -72 pt, Y +1080.5 pt").len(), 1);
        assert_eq!(panel.painted("X +72 pt [Transform · copy]").len(), 1);

        run(&mut panel.app(), "actionStudio.rename", json!({ "id": dragged, "name": "Second copy" }));
        run(&mut panel.app(), "actionStudio.setLock", json!({ "id": moved, "lock": "history" }));
        run(&mut panel.app(), "document.setUnits", json!({ "units": "mm" }));
        panel.room(egui::vec2(180.0, 400.0));
        panel.frame();
        assert_eq!(panel.painted("Second copy").len(), 1, "a renamed entry keeps its name");
        let distance = "X -25.4 mm, Y +381.1764 mm [history lock]";
        let runs = panel.painted_runs(distance);
        assert_eq!(runs.len(), 1, "{:?}", panel.texts());
        let (text, clip, elided) = runs[0];
        assert!(elided && text.right() <= clip.right(), "the distance ends in the row: {runs:?}");
        let named = panel.read_out().iter().any(|node| node.contains("Move") && node.contains(distance));
        assert!(named, "a screen reader reads all of it: {:?}", panel.read_out());
        panel.frame_with(vec![egui::Event::PointerMoved(text.center())]);
        panel.advance(2.0);
        panel.frame();
        panel.frame();
        assert_eq!(panel.painted(&format!("Move {distance}")).len(), 1, "the tooltip: {:?}", panel.texts());
    }

    #[test]
    fn copies_name_themselves_in_the_transform_detail() {
        let doc = Document::new(200.0, 200.0);
        let bare: Option<String> = None;
        let (name, detail) = entry_parts(
            "Transform",
            "object.transform",
            &json!({ "matrix": [1.0, 0.0, 0.5, 1.0, 0.0, 0.0], "copy": true }),
            &doc,
            &bare,
            Lock::None,
            false,
        );
        assert_eq!(name, "Shear", "the kind still leads");
        assert!(detail.contains("Transform") && detail.contains("copy"), "the command and the copy follow: {detail}");
        let (_, detail) = entry_parts("Rotate", "object.rotate", &json!({ "angle": 30.0, "copy": true }), &doc, &bare, Lock::None, false);
        assert!(detail.contains("copy"), "a copying rotate says it copies: {detail}");
        let (_, detail) = entry_parts("Rotate", "object.rotate", &json!({ "angle": 30.0 }), &doc, &bare, Lock::None, false);
        assert!(detail.is_empty(), "a rotate without a copy shows no detail: {detail}");
    }

    #[test]
    fn fill_and_stroke_details_omit_hex_and_keep_none() {
        let doc = Document::new(200.0, 200.0);
        let bare: Option<String> = None;
        let row = |command: &str, params: Value| entry_parts("Fill", command, &params, &doc, &bare, Lock::None, false);
        let (name, detail) = row("paint.setFill", json!({ "color": "#ff0000" }));
        assert_eq!(name, "Fill", "a hex fill keeps the command name instead of the hex code");
        assert!(detail.is_empty(), "and shows no redundant bracket detail: {detail}");
        let (name, _) = row("paint.setStroke", json!({ "color": [255.0, 0.0, 0.0] }));
        assert_eq!(name, "Fill", "a 0..255 triple omits its hex code");
        let (name, _) = row("paint.setFill", json!({ "color": { "gray": 0.5 } }));
        assert_eq!(name, "Fill", "a gray omits its hex code");
        let (name, _) = row("paint.setStroke", json!({ "color": { "l": 100.0, "a": 0.0, "b": 0.0 } }));
        assert_eq!(name, "Fill", "a Lab white omits its hex code");
        let (name, _) = row("paint.setFill", json!({ "color": { "c": 0.0, "m": 100.0, "y": 100.0, "k": 0.0 } }));
        assert!(!name.contains('#'), "a CMYK colour omits its hex code: {name}");
        let (name, _) = row("paint.setFill", json!({ "none": true }));
        assert_eq!(name, "none", "a cleared paint shows none, not nothing");
        let null = json!({ "swatch": null });
        let (name, _) = row("paint.setFill", null.clone());
        assert_eq!(name, "none", "a null swatch names none");
        let renamed = entry_parts("No outline", "paint.setStroke", &null, &doc, &bare, Lock::None, false);
        assert_eq!(renamed, ("No outline".to_string(), "[none]".to_string()), "a renamed entry keeps its name");
    }

    #[test]
    fn a_swatch_fill_resolves_the_same_swatch_as_a_plain_colour() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "swatch.new", json!({ "name": "Studio Red", "color": "#ff0000" }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "select.all", json!({}));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        // What the toolbar's swatch wells run: the same command with a swatch name.
        run(&mut app, "paint.setFill", json!({ "swatch": "Studio Red" }));
        // What the Color panel runs: the same command with a plain colour.
        run(&mut app, "paint.setStroke", json!({ "color": "#ff0000" }));
        let live = app.session.active().unwrap().action_studio.clone();
        let doc = app.session.active().unwrap().doc.clone();
        let hexes: Vec<String> = live
            .nodes
            .iter()
            .filter_map(|n| match n {
                LiveNode::Entry(e) if e.command == "paint.setFill" || e.command == "paint.setStroke" => {
                    Some(entry_swatch(&e.command, &e.params, &doc)?.hex)
                }
                _ => None,
            })
            .collect();
        assert_eq!(hexes, vec!["#FF0000", "#FF0000"], "a toolbar swatch pick resolves the same colour as a plain colour: {hexes:?}");
        let names: Vec<String> = live
            .nodes
            .iter()
            .filter_map(|n| match n {
                LiveNode::Entry(e) if e.command == "paint.setFill" || e.command == "paint.setStroke" => {
                    Some(entry_parts(&e.name, &e.command, &e.params, &doc, &e.hotkey, e.lock, false).0)
                }
                _ => None,
            })
            .collect();
        assert!(names.iter().all(|n| !n.contains('#')), "no 6-digit hex code appears in row names: {names:?}");
    }

    #[test]
    fn an_applied_effect_names_its_type_first() {
        let doc = Document::new(200.0, 200.0);
        let bare: Option<String> = None;
        let (name, detail) = entry_parts("Apply Effect", "effect.apply", &json!({ "effect": "stylize.dropShadow" }), &doc, &bare, Lock::None, false);
        assert_eq!(name, "Drop Shadow", "the effect type leads");
        assert!(detail.contains("Apply Effect"), "the command follows in brackets: {detail}");
        let spanish = <crate::i18n::Lang as crate::i18n::LangExt>::from_code("es").expect("Spanish");
        let shown = crate::i18n::in_language(spanish, || effect_detail("effect.apply", &json!({ "effect": "stylize.dropShadow" })));
        assert_eq!(shown, crate::i18n::effect_name(spanish, "stylize.dropShadow"), "in the interface language");
        assert_ne!(shown.as_deref(), Some("Drop Shadow"));
        let (name, detail) = entry_parts("Apply Effect", "effect.apply", &json!({}), &doc, &bare, Lock::None, false);
        assert_eq!(name, "Apply Effect", "without a known effect the name stays");
        assert!(detail.is_empty(), "and it shows no brackets: {detail}");
    }

    #[test]
    fn dragging_a_group_header_with_its_children_moves_the_group_once() {
        let mut live = recording_live();
        let a = live.record("a".into(), "a".into(), json!({})).unwrap();
        let b = live.record("b".into(), "b".into(), json!({})).unwrap();
        live.record("c".into(), "c".into(), json!({})).unwrap();
        let group = live.group_onto(b, a).unwrap();
        let rows = flatten(&live, &Document::new(200.0, 200.0), None);
        // The list drags the grabbed selection: the header with the selected child.
        let mv = craft::ui::contract::ReorderMove { key: group, keys: vec![group, b], to: 3, copy: false, parent: None };
        let commands = move_commands(&live, &rows, &mv);
        assert_eq!(commands.len(), 1, "the group drags as a single item, not once per dragged row");
        assert_eq!(commands[0].1["id"], json!(group), "the one move is the group's");
    }

    #[test]
    fn playing_a_group_starts_from_its_first_entry() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let first_two: Vec<u64> = app
            .session
            .active()
            .unwrap()
            .action_studio
            .nodes
            .iter()
            .filter_map(|n| match n {
                LiveNode::Entry(e) if e.command == "shape.rectangle" => Some(e.id),
                _ => None,
            })
            .collect();
        assert_eq!(first_two.len(), 2);
        let group = run(&mut app, "actionStudio.group", json!({ "id": first_two[1], "target": first_two[0] }))["group"].as_u64().unwrap();
        app.ui.action_playback.speed = PlaybackSpeed::Step;
        play_all(&mut app, &[group]);
        let playing = app.ui.action_studio_ui.playing.as_ref().expect("a stepped group play queues its entries");
        assert_eq!(playing.entries, first_two, "a played group starts from its first entry, in list order");
        app.ui.action_studio_ui.doc = Some(playing.document);
        app.ui.action_studio_ui.selection = Selection::single(first_two[0]);

        let command = "ui.actionStudio.playSelected";
        let mut states = CommandStates::default();
        menu_states(&app, &mut states);
        assert!(!states.get(&CommandRef::new(command)).unwrap().is_enabled());
        assert_eq!(play_item(&mut app, first_two[0]), Err(STILL_PLAYING.into()));
        play_all(&mut app, &first_two[..1]);
        assert_eq!(app.ui.status, STILL_PLAYING);
        app.ui_ctx = Some(crate::testing::ui_context());
        let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({ "command": command, "params": {} }));
        assert_eq!(reply["error"], STILL_PLAYING);

        let params = json!({ "id": first_two[0] });
        let rows = crate::menus::menu_entries(&app);
        let row = rows.iter().find(|row| row.command.as_deref() == Some(PLAY_ENTRY) && row.params == params).unwrap();
        let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({ "command": row.command, "params": row.params }));
        assert_eq!(reply["error"], STILL_PLAYING);
        let undo_steps = app.session.active().unwrap().history.undo.len();
        app.run("actionStudio.play", params).unwrap();
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo_steps + 1, "the engine plays the same id immediately");
        let playing = app.ui.action_studio_ui.playing.as_ref().unwrap();
        assert_eq!(playing.entries, first_two, "another play request leaves the group queued");
    }

    #[test]
    fn history_limit_requires_a_document() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.ui_ctx = Some(crate::testing::ui_context());
        let reply = crate::testing::control_reply(&mut app, "ui.menu.invoke", json!({ "command": LIMIT, "params": {} }));
        assert_eq!(reply["error"], "no document open");
    }

    /// The first frame of a panel that opens for a document keeps that document's stepped playback, which the Edit menu
    /// can start while the panel is closed, and drops another document's.
    #[test]
    fn opening_the_panel_keeps_the_documents_playback() {
        let (mut app, group) = grouped_app();
        app.ui.action_playback.speed = PlaybackSpeed::Step;
        let entries: Vec<u64> = app.session.active().unwrap().action_studio.find_group(group).unwrap().children.iter().map(|e| e.id).collect();
        assert_eq!(entries.len(), 2);
        app.run(PLAY_ENTRY, json!({ "id": group })).unwrap();
        let mut panel = Panel::new(app, show);
        assert_eq!(panel.app().ui.action_studio_ui.playing.as_ref().map(|playing| playing.entries.clone()), Some(entries));
        run(&mut panel.app(), "file.new", json!({ "width": 100, "height": 100 }));
        panel.frame();
        assert!(panel.app().ui.action_studio_ui.playing.is_none(), "the playback is the other document's");
    }

    fn entry_ids(app: &VectorcraftApp, command: &str) -> Vec<u64> {
        app.session
            .active()
            .unwrap()
            .action_studio
            .nodes
            .iter()
            .filter_map(|n| match n {
                LiveNode::Entry(e) if e.command == command => Some(e.id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn new_entries_select_the_last_by_default() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        let app = panel.app();
        let ui = &app.ui.action_studio_ui;
        let last = entry_ids(&app, "shape.rectangle").into_iter().max().unwrap();
        assert_eq!(ui.selection.lead, Some(last), "the last recorded entry is selected");
        assert!(!ui.manual, "nothing was picked by hand");
    }

    #[test]
    fn recording_a_new_entry_selects_it_even_after_a_manual_pick() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.click("Rectangle");
        panel.frame();
        let first = entry_ids(&panel.app(), "shape.rectangle")[0];
        assert_eq!(panel.app().ui.action_studio_ui.selection.lead, Some(first), "the click picks the first row");
        assert!(panel.app().ui.action_studio_ui.manual, "picking is manual");
        // Without a new entry, the manual pick stays selected.
        panel.frame();
        assert_eq!(panel.app().ui.action_studio_ui.selection.lead, Some(first), "a manual pick holds with no new entry");
        {
            let mut app = panel.app();
            run(&mut app, "shape.rectangle", json!({ "x": 160, "y": 20, "width": 60, "height": 60 }));
        }
        panel.frame();
        let app = panel.app();
        let last = entry_ids(&app, "shape.rectangle").into_iter().max().unwrap();
        assert_eq!(app.ui.action_studio_ui.selection.lead, Some(last), "a newly recorded entry is selected");
        assert!(!app.ui.action_studio_ui.manual, "following a new entry clears manual selection");
        assert_eq!(app.ui.action_studio_ui.seen, last);
    }

    #[test]
    fn clicking_empty_area_clears_the_selection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(panel.app().ui.action_studio_ui.selection.lead.is_some(), "a recorded entry is selected first");
        panel.click_at(egui::pos2(150.0, 800.0));
        panel.frame();
        let app = panel.app();
        assert_eq!(app.ui.action_studio_ui.selection.lead, None, "the empty click clears the selection");
        assert!(!app.ui.action_studio_ui.manual, "clearing hands back the default behaviour");
    }

    #[test]
    fn deleting_the_selection_falls_back_to_the_last() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        let last = entry_ids(&panel.app(), "shape.rectangle").into_iter().max().unwrap();
        assert_eq!(panel.app().ui.action_studio_ui.selection.lead, Some(last));
        panel.click("Delete Selected Entries");
        panel.frame();
        let app = panel.app();
        let first = entry_ids(&app, "shape.rectangle")[0];
        assert_eq!(app.ui.action_studio_ui.selection.lead, Some(first), "losing the selection falls back to the last entry left");
    }

    #[test]
    fn color_rows_paint_their_swatch() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "paint.setFill", json!({ "color": "#ff0000" }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(previews_of(&mut panel, Color::rgb(1.0, 0.0, 0.0)) >= 1, "the recorded colour paints a swatch");
    }

    #[test]
    fn locked_color_rows_still_paint_their_swatch() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "paint.setFill", json!({ "color": "#ff0000" }));
        let fill = entry_ids(&app, "paint.setFill")[0];
        run(&mut app, "actionStudio.setLock", json!({ "id": fill, "lock": "full" }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(previews_of(&mut panel, Color::rgb(1.0, 0.0, 0.0)) >= 1, "a locked colour row still paints its swatch");
    }

    #[test]
    fn hotkey_refuses_key_held_by_an_action() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        crate::panels::actions::tests_support::push_set(&mut app, "Test", Vec::new());
        let mut action = craft::automation::actions::Action::new("Hold F9", Vec::new());
        action.set = Some("Test".into());
        crate::panels::actions::model::set_function_key(&mut action, Some(crate::panels::actions::FunctionKey { key: 9, cmd: false, shift: false }));
        app.ui.actions.push(action).unwrap();
        assert!(hotkey_conflict(&app, "F9").is_some(), "F9 held by an Action must be refused");
        assert!(hotkey_conflict(&app, "F10").is_none(), "free F10 is allowed");
    }

    #[test]
    fn hotkey_does_not_play_when_key_is_taken_by_an_action() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let entry = entry_ids(&app, "shape.rectangle")[0];
        run(&mut app, "actionStudio.setHotkey", json!({ "id": entry, "hotkey": "F9" }));
        // An action later claims F9: pressing F9 in the panel must not play the entry.
        crate::panels::actions::tests_support::push_set(&mut app, "Test", Vec::new());
        let mut action = craft::automation::actions::Action::new("Hold F9", Vec::new());
        action.set = Some("Test".into());
        crate::panels::actions::model::set_function_key(&mut action, Some(crate::panels::actions::FunctionKey { key: 9, cmd: false, shift: false }));
        app.ui.actions.push(action).unwrap();
        let mut panel = Panel::new(app, show);
        let key = |pressed| egui::Event::Key { key: egui::Key::F9, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        panel.frame_with(vec![key(true), key(false)]);
        let mut app = panel.app();
        run(&mut app, "select.all", json!({}));
        assert_eq!(app.session.active().unwrap().selection.len(), 1, "F9 taken by an Action must not play the entry");
    }

    #[test]
    fn effect_gear_button_keeps_selection_and_blocks_locked_entries() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        let drawn = run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }))["id"].as_u64().unwrap();
        run(&mut app, "effect.apply", json!({ "ids": [drawn], "effect": "stylize.dropShadow", "params": {} }));
        let fx_id = entry_ids(&app, "effect.apply")[0];
        let sel_before = app.session.active().unwrap().selection.clone();
        let before = entries(&app);
        let mut panel = Panel::new(app, show);
        panel.frame();
        const GEAR: &str = "Effect Settings… (Drop Shadow)";
        panel.click(GEAR);
        panel.frame();
        {
            let app = panel.app();
            assert_eq!(app.session.active().unwrap().selection, sel_before, "clicking the gear preserves the selection");
            assert_eq!(entries(&app), before, "opening Effect Settings is not recorded");
            assert!(app.effect_dialogs.effect.is_some(), "clicking the gear opens the effect settings dialog");
        }
        // Fully locked effect entries disable the gear and clicking it opens no dialog.
        {
            let mut app = panel.app();
            app.effect_dialogs.effect = None;
            run(&mut app, "actionStudio.setLock", json!({ "id": fx_id, "lock": "full" }));
        }
        panel.frame();
        assert!(!panel.enabled(GEAR), "gear is disabled on a fully locked entry");
        let gear_pos = panel.rect(GEAR).center();
        panel.click_at(gear_pos);
        panel.frame();
        assert!(panel.app().effect_dialogs.effect.is_none(), "clicking the disabled gear opens no dialog");
    }

    /// The accessible name of the well that [`panel_on_a_color_well`] focuses.
    const WELL: &str = "Change Color… (Fill)";

    /// The panel and the dialogs with a red fill entry whose well has the focus, and the entry's id.
    fn panel_on_a_color_well() -> (Panel, u64) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "paint.setFill", json!({ "color": "#ff0000" }));
        let fill = entry_ids(&app, "paint.setFill")[0];
        let mut panel = Panel::showing(app, |app, ui| {
            show(app, ui);
            crate::testing::picks::dialogs(app, ui);
        });
        // The right arrow goes from the row to its More button and then to the well.
        panel.focus_role("Fill", Role::TREE_ITEM);
        (0..2).for_each(|_| panel.key(egui::Key::ArrowRight, egui::Modifiers::NONE));
        assert!(panel.focused_role(WELL, Role::COLOR_WELL), "the focus is on {}", panel.focus_stop());
        (panel, fill)
    }

    /// A color entry's well has a name, a role and its color for a screen reader, works by keyboard, and has the focus
    /// again after the Color Picker closes. A new color is announced.
    #[test]
    fn a_color_well_is_read_out_and_opens_the_color_picker_by_keyboard() {
        let (mut panel, _) = panel_on_a_color_well();
        assert_eq!(panel.value_role(WELL, Role::COLOR_WELL).as_deref(), Some("#ff0000"));
        assert!(panel.enabled_role(WELL, Role::COLOR_WELL));
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        let picker = open_picker(&panel.app()).expect("Enter opens the Color Picker");
        panel.frame();
        let said = panel.take_said();
        assert!(!said.contains(&played_text(1)), "Enter on the well plays nothing: {said:?}");
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(panel.ctx(), picker, "color", json!("#00ff00"))).unwrap();
        assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), picker)));
        (0..2).for_each(|_| panel.frame());
        assert_eq!(panel.take_said(), ["Color changed to #00FF00"]);
        assert_eq!(panel.value_role(WELL, Role::COLOR_WELL).as_deref(), Some("#00ff00"));
        assert!(panel.focused_role(WELL, Role::COLOR_WELL), "the focus is on {}", panel.focus_stop());
    }

    #[test]
    fn a_canceled_color_picker_gives_the_focus_back_to_the_color_well() {
        let (mut panel, _) = panel_on_a_color_well();
        let well = panel.focus_stop();
        panel.key(egui::Key::Space, egui::Modifiers::NONE);
        let picker = open_picker(&panel.app()).expect("Space opens the Color Picker");
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(panel.ctx(), picker, "color", json!("#0000ff"))).unwrap();
        (0..2).for_each(|_| panel.frame());
        let shown = panel.focus_stop();
        assert_ne!(shown, well, "the open picker takes the focus");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        (0..2).for_each(|_| panel.frame());
        assert_eq!(open_picker(&panel.app()), None, "Escape closes the picker");
        assert_eq!(panel.focus_stop(), well, "the focus was on {shown}");
        assert_eq!(panel.value_role(WELL, Role::COLOR_WELL).as_deref(), Some("#ff0000"));
        let said = panel.take_said();
        assert!(!said.iter().any(|text| text.contains("#0000FF")), "{said:?}");
    }

    /// The well of a fully locked entry tells its color and is disabled. An entry that is locked while its Color Picker
    /// is open keeps its color, and no new color is announced.
    #[test]
    fn a_locked_entrys_color_well_is_read_out_and_changes_nothing() {
        let (mut panel, fill) = panel_on_a_color_well();
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        let picker = open_picker(&panel.app()).expect("Enter opens the Color Picker");
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(panel.ctx(), picker, "color", json!("#0000ff"))).unwrap();
        run(&mut panel.app(), "actionStudio.setLock", json!({ "id": fill, "lock": "full" }));
        assert!(dialogs.with(|host| host.confirm_by_id(panel.ctx(), picker)));
        (0..2).for_each(|_| panel.frame());
        let said = panel.take_said();
        assert!(!said.iter().any(|text| text.contains("#0000FF")), "{said:?}");
        assert_eq!(panel.value_role(WELL, Role::COLOR_WELL).as_deref(), Some("#ff0000"));
        assert!(!panel.enabled_role(WELL, Role::COLOR_WELL));
        let well = panel.rect_role(WELL, Role::COLOR_WELL);
        assert!(well.width() > well.height(), "the well is wider than it is high: {well:?}");
        panel.click_at(well.center());
        assert_eq!(open_picker(&panel.app()), None, "a click on a locked entry's well opens nothing");
    }

    #[test]
    fn copying_a_color_code_keeps_the_entry() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "paint.setFill", json!({ "color": "#ff0000" }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.secondary_click("Fill");
        panel.click_menu_item("Copy Color Code");
        panel.frame();
        let app = panel.app();
        let params = app.session.active().unwrap().action_studio.find_entry(entry_ids(&app, "paint.setFill")[0]).unwrap().params.clone();
        assert_eq!(params, json!({ "color": "#ff0000" }), "copying changes nothing");
    }

    #[test]
    fn the_color_editor_uses_the_swatches_color_picker() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "paint.setFill", json!({ "color": "#ff0000" }));
        let mut app = crate::testing::windowed(app);
        let fill_id = entry_ids(&app, "paint.setFill")[0];
        open_color_editor(&mut app, fill_id);
        let picker_id = crate::dialogs::color_picker::open_picker(&app).expect("the Swatches Color Picker opens");
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker_id, "color", json!("#00ff00"))).unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, picker_id));
        crate::dialogs::color_picker::pump(&mut app, &ctx);
        assert!(crate::dialogs::color_picker::open_picker(&app).is_none(), "confirming closes the picker");
        let params = app.session.active().unwrap().action_studio.find_entry(fill_id).unwrap().params.clone();
        assert_eq!(params, json!({ "color": [0.0, 1.0, 0.0] }), "confirming writes the picked colour in its native model");
        assert_eq!(entry_ids(&app, "paint.setFill").len(), 1, "no duplicate fill entry is recorded");
    }

    #[test]
    fn a_swatch_picked_for_an_entry_is_recorded_in_its_own_values() {
        let ink = vectorcraft_color::Color::cmyk(0.1, 0.85, 0.35, 0.05);
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "swatch.new", json!({ "name": "Ink", "color": crate::panels::color_json(&ink) }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "paint.setFill", json!({ "color": "#ff0000" }));
        let mut app = crate::testing::windowed(app);
        let fill_id = entry_ids(&app, "paint.setFill")[0];
        open_color_editor(&mut app, fill_id);
        let picker = app.color_dialogs.pickers.last().unwrap();
        let (picker_id, index) = (picker.id, picker.view[0].2.iter().position(|swatch| swatch.name == "Ink").unwrap());
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, picker_id, "swatch", json!([0, index]))).unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, picker_id));
        crate::dialogs::color_picker::pump(&mut app, &ctx);
        let st = app.session.active().unwrap();
        let params = &st.action_studio.find_entry(fill_id).unwrap().params;
        assert_eq!(color_value_of("paint.setFill", params, &st.doc), Some(ink));
        // The command refuses a hex color with an alpha part, so the entry shows none.
        assert_eq!(color_value_of("paint.setFill", &json!({ "color": "#ff000080" }), &st.doc), None);
    }

    #[test]
    fn effect_rows_offer_their_settings() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        let drawn = run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }))["id"].as_u64().unwrap();
        run(&mut app, "effect.apply", json!({ "ids": [drawn], "effect": "threeD.extrude", "params": {} }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        // A row's accessible name holds its name and its detail.
        let name = {
            let app = panel.app();
            let st = app.session.active().unwrap();
            flatten(&st.action_studio, &st.doc, None).into_iter().find(|r| r.effect.is_some()).map(|r| format!("{}, {}", r.name, r.detail)).unwrap()
        };
        panel.secondary_click(&name);
        assert!(panel.shows("Effect Settings…"), "a known effect offers its settings");
    }

    #[test]
    fn hex_codes_parse_both_cases_with_or_without_a_hash() {
        assert_eq!(parse_hex_color("#ff0000"), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(parse_hex_color("00FF00"), Some(Color32::from_rgb(0, 255, 0)));
        assert_eq!(parse_hex_color("#0000ff"), Some(Color32::BLUE));
        for bad in ["", "#fff", "#gggggg", "#ff00000", "red", "#ff00"] {
            assert_eq!(parse_hex_color(bad), None, "{bad:?} is not a hex code");
        }
    }

    #[test]
    fn hex_codes_round_trip() {
        assert_eq!(hex_of_color(Color32::from_rgb(255, 0, 0)), "#FF0000");
        for code in ["#FF0000", "#00ff00", "#0000FF"] {
            assert_eq!(hex_of_color(parse_hex_color(code).unwrap()), code.to_ascii_uppercase());
        }
    }

    #[test]
    fn color_rows_resolve_their_hex() {
        let doc = Document::new(200.0, 200.0);
        let swatch = entry_swatch("paint.setFill", &json!({ "color": "#ff0000" }), &doc).expect("a hex colour resolves");
        assert_eq!(swatch.hex.as_str(), "#FF0000");
        assert_eq!(swatch.color, Color32::from_rgb(255, 0, 0));
        assert!(entry_swatch("paint.setFill", &json!({ "none": true }), &doc).is_none(), "none paints no swatch");
        assert!(entry_swatch("object.rotate", &json!({ "angle": 5 }), &doc).is_none(), "a transform is no colour");
    }

    #[test]
    fn effect_rows_open_settings_only_for_known_effects() {
        assert_eq!(entry_effect("effect.apply", &json!({ "effect": "threeD.extrude" })), Some("threeD.extrude".to_string()));
        assert_eq!(entry_effect("appearance.addEffect", &json!({ "effect": "stylize.dropShadow" })), Some("stylize.dropShadow".to_string()));
        assert_eq!(entry_effect("object.vectorHalftone", &json!({})), Some("object.vectorHalftone".to_string()));
        assert_eq!(entry_effect("effect.apply", &json!({ "effect": "missing.effect" })), None);
        assert_eq!(entry_effect("paint.setFill", &json!({ "color": "#ff0000" })), None);
    }

    #[test]
    fn effect_settings_edits_entry_in_place_and_halftone_reopens() {
        use craft::ui::patterns::form_dialogs::HostedParamDialog;

        let effect = vectorcraft_effects::addons::halftone::HALFTONE;
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        let drawn = run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }))["id"].as_u64().unwrap();
        run(&mut app, "effect.apply", json!({ "ids": [drawn], "effect": effect, "params": { "frequency": 12.0 } }));
        let entry_id = entry_ids(&app, "effect.apply")[0];
        let count_before = entries(&app);
        let stored_before = app.session.active().unwrap().action_studio.find_entry(entry_id).unwrap().params.clone();
        // Open Effect Settings… for Vector Halftone: must seed with 12.0 and update in place on OK.
        crate::dialogs::effect::open_for_action_studio(&mut app, entry_id, effect, stored_before).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let dialog_id = app.effect_dialogs.effect.as_ref().unwrap().id;
        let shown = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(dialog_id).unwrap().fields().number("frequency"));
        assert_eq!(shown, Some(12.0), "Vector Halftone reopens with the entry's recorded frequency");
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog_id, "frequency", json!(27.0))).unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog_id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.effect_dialogs.effect.is_none(), "OK closes the dialog");
        assert_eq!(entries(&app), count_before, "Effect Settings… does not record a new entry");
        let updated = app.session.active().unwrap().action_studio.find_entry(entry_id).unwrap().params.clone();
        assert_eq!(updated["params"]["frequency"].as_f64(), Some(27.0), "entry params updated in place: {updated}");
    }

    /// Effect Settings… of a recorded 3D effect, opened from its row, writes every setting into the entry and not only the
    /// changed one.
    #[test]
    fn effect_settings_of_a_three_d_effect_writes_every_setting() {
        let effect = vectorcraft_effects::EXTRUDE;
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        let rectangle = json!({ "x": 20, "y": 20, "width": 60, "height": 60 });
        let [plain, drawn] = [(); 2].map(|()| run(&mut app, "shape.rectangle", rectangle.clone())["id"].clone());
        run(&mut app, "effect.apply", json!({ "ids": [drawn], "effect": effect, "params": { "depth": 20 } }));
        let entry = entry_ids(&app, "effect.apply")[0];
        // The dialog previews the entry as a new effect, which an object with a 3D effect refuses.
        run(&mut app, "select.set", json!({ "ids": [plain] }));
        let mut panel = Panel::showing(app, |app, ui| {
            show(app, ui);
            crate::testing::picks::dialogs(app, ui);
        });
        panel.click("Effect Settings… (Extrude & Bevel)");
        panel.frame();
        let ctx = panel.ctx().clone();
        let (dialog, _) = panel.app().three_d_dialog.as_ref().and_then(|open| open.owner()).expect("the button opens the 3D dialog");
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| host.set_json_field(&ctx, dialog, "rotationX", json!(25.0))).unwrap();
        dialogs.with(|host| host.confirm_by_id(&ctx, dialog));
        (0..2).for_each(|_| panel.frame());
        assert!(panel.app().three_d_dialog.is_none(), "OK closes the dialog");
        let recorded = panel.app().session.active().unwrap().action_studio.find_entry(entry).unwrap().params["params"].clone();
        let defaults = vectorcraft_effects::default_params(effect).unwrap();
        for (key, default) in defaults.as_object().unwrap().iter().filter(|(_, default)| !default.is_null()) {
            let expected = match key.as_str() {
                "depth" => &json!(20.0),
                "rotationX" => &json!(25.0),
                _ => default,
            };
            let same = recorded[key] == *expected || expected.as_f64().is_some_and(|number| recorded[key].as_f64() == Some(number));
            assert!(same, "{key}: {} and not {expected}", recorded[key]);
        }
    }

    /// Effect Settings… of a recorded Convert to Shape has no Apply to Fills and Strokes box, also with a path selected,
    /// and OK keeps the entry's `onArt`.
    #[test]
    fn effect_settings_keeps_the_entrys_on_art() {
        let effect = "convertToShape.ellipse";
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        let drawn = run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }))["id"].as_u64().unwrap();
        run(&mut app, "effect.apply", json!({ "ids": [drawn], "effect": effect, "params": { "onArt": false } }));
        let entry_id = entry_ids(&app, "effect.apply")[0];
        let stored = |app: &VectorcraftApp| app.session.active().unwrap().action_studio.find_entry(entry_id).unwrap().params.clone();
        let recorded = stored(&app);
        crate::dialogs::effect::open_for_action_studio(&mut app, entry_id, effect, recorded).unwrap();
        let open = app.effect_dialogs.effect.as_ref().unwrap();
        assert_eq!(open.cx.on_art, None);
        let (ctx, dialog_id) = (app.ui_ctx.clone().unwrap(), open.id);
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog_id, "extraW", json!(27.0))).unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog_id));
        crate::dialogs::host::pump(&mut app, &ctx);
        let updated = stored(&app);
        assert_eq!((updated["params"]["extraW"].as_f64(), &updated["params"]["onArt"]), (Some(27.0), &json!(false)), "{updated}");
    }

    #[test]
    fn vector_halftone_command_reopens_and_updates_in_place() {
        use craft::ui::patterns::form_dialogs::HostedParamDialog;

        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "object.vectorHalftone", json!({ "frequency": 15.0 }));
        let entry_id = entry_ids(&app, "object.vectorHalftone")[0];
        let count_before = entries(&app);
        let stored_before = app.session.active().unwrap().action_studio.find_entry(entry_id).unwrap().params.clone();
        crate::dialogs::halftone::open_for_action_studio(&mut app, entry_id, stored_before).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let dialog_id = app.effect_dialogs.halftone.as_ref().unwrap().id;
        let shown = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(dialog_id).unwrap().fields().number("frequency"));
        assert_eq!(shown, Some(15.0), "object.vectorHalftone reopens with its recorded frequency");
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog_id, "frequency", json!(25.0))).unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog_id));
        crate::dialogs::host::pump(&mut app, &ctx);
        assert!(app.effect_dialogs.halftone.is_none(), "OK closes the dialog");
        assert_eq!(entries(&app), count_before, "updating Vector Halftone records no new entry");
        let updated = app.session.active().unwrap().action_studio.find_entry(entry_id).unwrap().params.clone();
        assert_eq!(updated["frequency"].as_f64(), Some(25.0), "entry params updated in place: {updated}");
    }

    /// Sets `field` in the open Effect Settings dialog `dialog` and presses OK; the entry's params after it.
    fn confirm_with(app: &mut VectorcraftApp, dialog: craft::ui::dialog::DialogId, entry: u64, field: &str, value: Value) -> Value {
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, field, value)).unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, dialog));
        crate::dialogs::host::pump(app, &ctx);
        app.session.active().unwrap().action_studio.find_entry(entry).unwrap().params.clone()
    }

    /// Sets `field` in the open Effect Settings dialog `dialog` and shows its preview for one frame; the previewed params.
    fn previewed_with(app: &mut VectorcraftApp, dialog: craft::ui::dialog::DialogId, field: &str, value: Value) -> Value {
        let ctx = app.ui_ctx.clone().unwrap();
        let show = |app: &mut VectorcraftApp, on: bool| {
            app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, "preview", json!(on))).unwrap();
            crate::dialogs::host::pump(app, &ctx);
        };
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, field, value)).unwrap();
        show(app, true);
        let previewed = app.session.active().unwrap().interaction.as_ref().unwrap().preview.clone().unwrap().1;
        show(app, false);
        previewed
    }

    #[test]
    fn effect_settings_keeps_a_recorded_color_until_it_is_edited() {
        let cmyk = serde_json::to_value(Color::cmyk(0.1, 0.9, 0.2, 0.0)).unwrap();
        for color in [json!("#ff000080"), cmyk, json!([1.0, 0.0, 0.0])] {
            let effect = "stylize.dropShadow";
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
            run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
            run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
            run(&mut app, "effect.apply", json!({ "effect": effect, "params": { "color": color, "blur": 3.0 } }));
            let entry = entry_ids(&app, "effect.apply")[0];
            let open = |app: &mut VectorcraftApp| {
                let recorded = app.session.active().unwrap().action_studio.find_entry(entry).unwrap().params.clone();
                crate::dialogs::effect::open_for_action_studio(app, entry, effect, recorded).unwrap();
                app.effect_dialogs.effect.as_ref().unwrap().id
            };
            let dialog = open(&mut app);
            let previewed = previewed_with(&mut app, dialog, "blur", json!(8.0));
            assert_eq!(previewed["params"]["color"], color, "the preview draws the recorded color");
            let updated = confirm_with(&mut app, dialog, entry, "blur", json!(9.0));
            assert_eq!(updated["params"]["blur"].as_f64(), Some(9.0));
            assert_eq!(updated["params"]["color"], color, "an edit of Blur keeps the recorded color");

            let dialog = open(&mut app);
            let previewed = previewed_with(&mut app, dialog, "color", json!([0.0, 0.0, 1.0]));
            assert_eq!(previewed["params"]["color"], "#0000ff", "the preview draws an edited color");
            let updated = confirm_with(&mut app, dialog, entry, "color", json!([0.0, 1.0, 0.0]));
            assert_eq!(updated["params"]["color"], "#00ff00", "an edited color replaces {color}");
        }
    }

    /// The preview and OK of a recorded Transform send the stacking order that the entry gives, the default one included,
    /// and none for an entry without one.
    #[test]
    fn effect_settings_previews_the_recorded_stacking_order() {
        for order in [None, Some("below"), Some("above")] {
            let effect = "distort.transform";
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
            run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
            run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
            let mut params = json!({ "copies": 2, "moveH": 10 });
            if let Some(order) = order {
                params["stackOrder"] = json!(order);
            }
            run(&mut app, "effect.apply", json!({ "effect": effect, "params": params }));
            let entry = entry_ids(&app, "effect.apply")[0];
            let recorded = app.session.active().unwrap().action_studio.find_entry(entry).unwrap().params.clone();
            crate::dialogs::effect::open_for_action_studio(&mut app, entry, effect, recorded).unwrap();
            let dialog = app.effect_dialogs.effect.as_ref().unwrap().id;
            let previewed = previewed_with(&mut app, dialog, "copies", json!(3));
            assert_eq!(previewed["params"].get("stackOrder").and_then(Value::as_str), order, "the preview");
            let updated = confirm_with(&mut app, dialog, entry, "copies", json!(4));
            assert_eq!(updated["params"].get("stackOrder").and_then(Value::as_str), order, "the entry");
        }
    }

    /// A drawing with a recorded `object.vectorHalftone` entry of `params`, and a rectangle selected for its preview.
    fn recorded_halftone(params: Value) -> (VectorcraftApp, u64) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "object.vectorHalftone", params);
        run(&mut app, "shape.rectangle", json!({ "x": 100, "y": 100, "width": 60, "height": 60 }));
        let entry = entry_ids(&app, "object.vectorHalftone")[0];
        (app, entry)
    }

    /// Opens Effect Settings of the halftone entry `entry` on its params; the dialog.
    fn open_halftone(app: &mut VectorcraftApp, entry: u64) -> craft::ui::dialog::DialogId {
        let recorded = app.session.active().unwrap().action_studio.find_entry(entry).unwrap().params.clone();
        crate::dialogs::halftone::open_for_action_studio(app, entry, recorded).unwrap();
        app.effect_dialogs.halftone.as_ref().unwrap().id
    }

    #[test]
    fn vector_halftone_settings_apply_a_picked_style_and_keep_recorded_overrides() {
        let (mut app, entry) = recorded_halftone(json!({ "frequency": 15.0, "style": "GRID", "shape": "line", "angle": 30.0 }));
        let dialog = open_halftone(&mut app, entry);
        let previewed = previewed_with(&mut app, dialog, "frequency", json!(24.0));
        assert_eq!((&previewed["shape"], previewed["angle"].as_f64()), (&json!("line"), Some(30.0)), "the preview draws the recorded dots");
        let updated = confirm_with(&mut app, dialog, entry, "frequency", json!(25.0));
        assert_eq!((&updated["shape"], updated["angle"].as_f64()), (&json!("line"), Some(30.0)));

        let dialog = open_halftone(&mut app, entry);
        let previewed = previewed_with(&mut app, dialog, "style", json!("custom"));
        assert_eq!(previewed["shape"], "line");
        assert_eq!(previewed["angle"].as_f64(), Some(30.0));
        let updated = confirm_with(&mut app, dialog, entry, "angle", json!(10.0));
        assert_eq!(updated["style"], "custom");
        assert_eq!(updated["shape"], "line");
        assert_eq!(updated["angle"].as_f64(), Some(10.0));

        let dialog = open_halftone(&mut app, entry);
        let previewed = previewed_with(&mut app, dialog, "style", json!("gridDots"));
        assert_eq!(previewed["style"], "gridDots");
        assert_eq!((previewed.get("shape"), previewed.get("angle")), (None, None), "the preview applies the picked style's shape and angle");
        let updated = confirm_with(&mut app, dialog, entry, "style", json!("gridDots"));
        assert_eq!(updated["style"], "gridDots");
        assert_eq!((updated.get("shape"), updated.get("angle")), (None, None), "a picked style applies its own shape and angle");
    }

    #[test]
    fn vector_halftone_settings_keep_a_recorded_color_until_it_is_edited() {
        let color = json!({ "c": 10, "m": 90, "y": 20, "k": 0 });
        let (mut app, entry) = recorded_halftone(json!({ "frequency": 15.0, "color": color }));
        let dialog = open_halftone(&mut app, entry);
        let previewed = previewed_with(&mut app, dialog, "frequency", json!(24.0));
        assert_eq!(previewed["color"], color, "the preview draws the recorded color");
        let updated = confirm_with(&mut app, dialog, entry, "frequency", json!(25.0));
        assert_eq!(updated["frequency"].as_f64(), Some(25.0));
        assert_eq!(updated["color"], color, "an edit of Frequency keeps the recorded color");

        let dialog = open_halftone(&mut app, entry);
        let previewed = previewed_with(&mut app, dialog, "color", json!([0.0, 0.0, 1.0]));
        assert_eq!(previewed["color"], "#0000ff", "the preview draws an edited color");
        let updated = confirm_with(&mut app, dialog, entry, "color", json!([0.0, 1.0, 0.0]));
        assert_eq!(updated["color"], "#00ff00", "an edited color replaces the recorded one");
    }

    /// The command reads inks above 1 as percent, and the Color row shows the color that it draws the dots in.
    #[test]
    fn vector_halftone_settings_show_the_color_that_the_command_draws() {
        use craft::ui::patterns::form_dialogs::HostedParamDialog;

        let (mut app, entry) = recorded_halftone(json!({ "frequency": 15.0, "color": { "model": "cmyk", "c": 50, "m": 0, "y": 0, "k": 0 } }));
        let dialog = open_halftone(&mut app, entry);
        let shown = app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(dialog).unwrap().fields().color("color"));
        assert_eq!(shown, Some(crate::dialogs::row_color::shown(&Color::cmyk(0.5, 0.0, 0.0, 0.0))));
    }

    #[test]
    fn record_on_start_menu_item_toggles_pref() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        assert!(!app.session.prefs.action_studio_auto_record);
        super::run(&mut app, "ui.actionStudio.recordOnStart", &json!({})).unwrap().unwrap();
        assert!(app.session.prefs.action_studio_auto_record);
        super::run(&mut app, "ui.actionStudio.recordOnStart", &json!({})).unwrap().unwrap();
        assert!(!app.session.prefs.action_studio_auto_record);
    }

    #[test]
    fn played_text_counts_the_entries() {
        assert_eq!(played_text(1), "1 item played");
        assert_eq!(played_text(3), "3 items played");
    }

    #[test]
    fn playback_reports_placed_file_notes_in_the_status_bar() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("placed.svg");
        // The import keeps the filter as a live effect, except on art skewed as far as this.
        std::fs::write(
            &file,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200">
                <filter id="noise"><feTurbulence baseFrequency="0.05"/></filter>
                <rect x="0.1" y="0.02" width="0.06" height="0.06" transform="skewX(89.95)" filter="url(#noise)"/>
            </svg>"##,
        )
        .unwrap();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({"width": 200, "height": 200}));
        run(&mut app, "actionStudio.setRecording", json!({"paused": false}));
        let placed = app.session.execute("file.place", &json!({"path": file, "link": false})).unwrap();
        let warning = placed["warnings"].as_array().unwrap().iter().find_map(|note| note.as_str().filter(|text| text.contains("feTurbulence")));
        let warning = warning.expect("the placed SVG reports its unsupported filter");
        let entry = entry_ids(&app, "file.place")[0];
        app.ui.action_playback.speed = PlaybackSpeed::Accelerated;
        app.ui.status.clear();

        super::play(&mut app, entry);

        assert!(app.ui.status.contains(warning), "placement note appears after playing the entry: {}", app.ui.status);
    }

    /// An app whose list holds one open group of two entries, "First step" and "Second step", and
    /// the group's id.
    fn grouped_app() -> (VectorcraftApp, u64) {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.rectangle", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let ids = entry_ids(&app, "shape.rectangle");
        run(&mut app, "actionStudio.rename", json!({ "id": ids[0], "name": "First step" }));
        run(&mut app, "actionStudio.rename", json!({ "id": ids[1], "name": "Second step" }));
        let group = run(&mut app, "actionStudio.group", json!({ "id": ids[1], "target": ids[0] }))["group"].as_u64().unwrap();
        (app, group)
    }

    fn tick_playback(app: &mut VectorcraftApp, ui: &mut Ui) {
        let (ctx, now) = (ui.ctx().clone(), ui.input(|i| i.time));
        advance_playback(app, &ctx, now);
    }

    /// The panel with the step the app's frame loop runs before it, so stepped playback moves on.
    fn show_with_playback(app: &mut VectorcraftApp, ui: &mut Ui) {
        tick_playback(app, ui);
        show(app, ui);
    }

    #[test]
    fn playback_moves_no_footer_button_and_is_announced_once() {
        const BUTTONS: [&str; 4] = ["Clear Action Studio List", "Delete Selected Entries", "Lock Selected Entries", "Ungroup Selected"];
        for speed in [PlaybackSpeed::Accelerated, PlaybackSpeed::Pause] {
            let (mut app, group) = grouped_app();
            app.ui.action_playback.speed = speed;
            app.ui.action_playback.seconds = 60;
            let mut panel = Panel::new(app, if speed == PlaybackSpeed::Accelerated { show } else { show_with_playback });
            // The buttons fill most of the footer, so there is no room beside them.
            panel.room(egui::vec2(260.0, 400.0));
            panel.frame();
            panel.app().ui.action_studio_ui.selection = Selection::single(group);
            panel.frame();
            let places = |panel: &Panel| BUTTONS.map(|name| panel.rect_role(name, Role::BUTTON));
            let still = places(&panel);
            let play = panel.rect_role("Play Selected Entry or Group", Role::BUTTON);
            panel.take_said();
            panel.click_role("Play Selected Entry or Group", Role::BUTTON);
            panel.frame();
            if speed == PlaybackSpeed::Pause {
                // The second step waits for its pause to end.
                assert_eq!(panel.rect_role("Stop Playback", Role::BUTTON), play, "Stop takes the place of Play");
                assert_eq!(places(&panel), still, "the buttons keep their places during the playback");
                let mut app = panel.app();
                app.ui.action_playback.speed = PlaybackSpeed::Step;
                let playing = app.ui.action_studio_ui.playing.as_mut().expect("the playback waits before its second step");
                playing.due = 0.0;
                playing.pause_pending = false;
            }
            for _ in 0..3 {
                panel.frame();
                assert_eq!(places(&panel), still, "{speed:?}: the buttons keep their places");
                assert_eq!(panel.rect_role("Play Selected Entry or Group", Role::BUTTON), play, "{speed:?}: Play is back in its place");
                assert!(panel.painted(&played_text(2)).is_empty(), "{speed:?}: nothing is drawn for a finished playback");
            }
            let said: Vec<String> = panel.take_said().into_iter().filter(|said| *said == played_text(2)).collect();
            assert_eq!(said.len(), 1, "{speed:?}: screen readers hear the count once");

            if speed == PlaybackSpeed::Accelerated {
                super::run(&mut panel.app(), "ui.actionStudio.playSelected", &Value::Null).unwrap().unwrap();
                assert_eq!(panel.app().ui.action_studio_ui.played, Some(2), "menu playback queues the count");
                panel.frame();
                assert_eq!(panel.app().ui.action_studio_ui.played, None, "the panel consumes the count");
                let both_played = played_text(2);
                assert_eq!(panel.take_said().iter().filter(|said| **said == both_played).count(), 1);
                panel.frame();
                assert!(!panel.take_said().contains(&both_played), "the next frame does not repeat the announcement");
            }
        }
    }

    #[test]
    fn a_double_clicked_entry_is_announced_and_a_failed_one_is_not() {
        let (mut app, _) = grouped_app();
        app.ui.action_playback.speed = PlaybackSpeed::Accelerated;
        record_broken_step(&mut app);
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.take_said();
        let at = panel.painted("First step")[0].center();
        panel.double_click_at(at);
        panel.frame();
        let single_played = played_text(1);
        assert_eq!(panel.take_said().iter().filter(|said| **said == single_played).count(), 1, "the played entry is announced");

        panel.advance(1.0);
        panel.app().ui.status.clear();
        let at = panel.painted("Broken step")[0].center();
        panel.double_click_at(at);
        panel.frame();
        assert!(panel.app().ui.status.contains("no.such.command"), "the refusal is shown");
        assert!(
            !panel.take_said().iter().any(|said| said == &single_played || said.ends_with(" items played")),
            "failed playback has no completion announcement"
        );
    }

    /// Playbacks that end before the panel is drawn again are announced as one count.
    #[test]
    fn playbacks_that_end_in_one_frame_are_counted_together() {
        let (app, _) = grouped_app();
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.take_said();
        queue_played(&mut panel.app(), 1);
        queue_played(&mut panel.app(), 2);
        panel.frame();
        let counts = [1, 2, 3].map(played_text);
        let said: Vec<String> = panel.take_said().into_iter().filter(|said| counts.contains(said)).collect();
        assert_eq!(said, [played_text(3)]);
        panel.frame();
        assert_eq!(panel.app().ui.action_studio_ui.played, None, "announced once");
    }

    fn record_broken_step(app: &mut VectorcraftApp) -> u64 {
        let live = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().action_studio);
        live.record("Broken step".into(), "no.such.command".into(), json!({})).unwrap()
    }

    #[test]
    fn stepped_playback_announces_successful_entries_after_an_error() {
        let (mut app, group) = grouped_app();
        let first = app.session.active().unwrap().action_studio.find_group(group).unwrap().children[0].id;
        let broken = record_broken_step(&mut app);
        app.ui.action_playback.speed = PlaybackSpeed::Step;
        let mut panel = Panel::new(app, tick_playback);
        play_all(&mut panel.app(), &[first, broken]);
        for _ in 0..4 {
            panel.frame();
        }
        assert!(panel.app().ui.status.contains("no.such.command"), "the playback error is shown");
        let single_played = played_text(1);
        assert_eq!(panel.take_said().iter().filter(|said| **said == single_played).count(), 1);
    }

    #[test]
    fn last_visible_child_skips_rows_below_the_list() {
        let list = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 40.0));
        let visible = Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(100.0, 50.0));
        let below = Rect::from_min_max(egui::pos2(0.0, 50.0), egui::pos2(100.0, 70.0));
        let rects = HashMap::from([(1, visible), (2, below)]);
        assert_eq!(last_visible_child(list, &[2], &rects), None);
        assert_eq!(last_visible_child(list, &[1, 2], &rects), Some(visible));
    }

    #[test]
    fn a_group_link_starts_at_its_header_or_at_the_top_of_the_list_on_the_side_of_the_arrow() {
        let row = |at: f32| Rect::from_min_size(egui::pos2(10.0, 100.0 + at * 20.0), egui::vec2(200.0, 20.0));
        let list = Rect::from_min_size(egui::pos2(10.0, 90.0), egui::vec2(200.0, 300.0));
        let (x, line) = group_link(list, Some(row(0.0)), row(2.0), 15.0, false);
        assert_eq!((x, line.min, line.max), (25.0, 119.0, 150.0), "from under the header to the middle of the last child");
        let (x, line) = group_link(list, None, row(2.0), 15.0, true);
        assert_eq!((x, line.min, line.max), (195.0, 90.0, 150.0), "mirrored, and from the list's top without a header");
        let (_, line) = group_link(list, Some(row(-3.0)), row(14.2), 15.0, false);
        assert_eq!((line.min, line.max), (90.0, 390.0), "only the part inside the list when both rows reach past it");
    }

    #[test]
    fn a_group_link_lies_beside_the_lock_icons_of_its_entries() {
        let (mut app, group) = grouped_app();
        // The colour swatch and, on the selected row, the menu button take room from the third row's name.
        run(&mut app, "paint.setFill", json!({ "color": "#ff8800" }));
        let fill = entry_ids(&app, "paint.setFill")[0];
        run(&mut app, "actionStudio.rename", json!({ "id": fill, "name": "Third step" }));
        run(&mut app, "actionStudio.move", json!({ "id": fill, "parent": group, "index": 2 }));
        run(&mut app, "actionStudio.setLock", json!({ "id": group, "lock": "history" }));
        let entries: Vec<u64> = app.session.active().unwrap().action_studio.find_group(group).unwrap().children.iter().map(|e| e.id).collect();
        assert_eq!(entries.len(), 3, "the group holds the three steps");
        for id in entries {
            run(&mut app, "actionStudio.setLock", json!({ "id": id, "lock": "history" }));
        }
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.app().ui.action_studio_ui.selection = Selection::single(fill);
        for width in [180.0, 260.0, 420.0] {
            panel.room(egui::vec2(width, 400.0));
            panel.frame();
            let first = panel.painted("First step")[0];
            let (top, names) = (first.top(), first.left());
            let bottom = panel.painted("Third step")[0].bottom();
            let icons: Vec<Rect> = panel
                .clipped_shapes()
                .iter()
                .filter(|(_, shape)| match shape {
                    egui::Shape::Mesh(mesh) => mesh.texture_id != egui::TextureId::default(),
                    egui::Shape::Rect(rect) => rect.brush.is_some(),
                    _ => false,
                })
                .map(|(_, shape)| shape.visual_bounding_rect())
                .filter(|rect| rect.center().y > top && rect.center().y < bottom && rect.center().x < names)
                .collect();
            assert_eq!(icons.len(), 4, "width {width}: three locks and one chain, not {icons:?}");
            for (at, icon) in icons.iter().enumerate() {
                assert!(!icons[at + 1..].iter().any(|other| icon.intersects(*other)), "width {width}: the icons lie apart: {icons:?}");
            }
        }
    }

    #[test]
    fn a_click_on_a_row_icon_selects_the_row_and_pauses_nothing() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        run(&mut app, "shape.ellipse", json!({ "x": 90, "y": 20, "width": 60, "height": 60 }));
        let id = entry_ids(&app, "shape.rectangle")[0];
        run(&mut app, "actionStudio.rename", json!({ "id": id, "name": "First step" }));
        run(&mut app, "actionStudio.setLock", json!({ "id": id, "lock": "history" }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        let name = panel.painted("First step")[0];
        panel.click_at(egui::pos2(name.left() - 14.0, name.center().y));
        panel.frame();
        let app = panel.app();
        assert_eq!(app.ui.action_studio_ui.selection.lead, Some(id), "the row is selected");
        assert!(!app.session.active().unwrap().action_studio.find_entry(id).unwrap().pause_type, "its command type still records");
    }

    /// How many rectangle and ellipse entries drawing one of each adds.
    fn recorded_by_drawing(panel: &Panel) -> [usize; 2] {
        let counts = |app: &VectorcraftApp| ["shape.rectangle", "shape.ellipse"].map(|command| entry_ids(app, command).len());
        let mut app = panel.app();
        let before = counts(&app);
        for command in ["shape.rectangle", "shape.ellipse"] {
            run(&mut app, command, json!({ "x": 20, "y": 90, "width": 60, "height": 60 }));
        }
        let after = counts(&app);
        [after[0] - before[0], after[1] - before[1]]
    }

    #[test]
    fn the_row_menu_pauses_and_resumes_recording_of_the_entrys_command() {
        const PAUSE: &str = "Pause Recording of This Command";
        const RESUME_ALL: &str = "Resume Recording All Command Types";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        for x in [20, 90] {
            run(&mut app, "shape.rectangle", json!({ "x": x, "y": 20, "width": 60, "height": 60 }));
        }
        let ids = entry_ids(&app, "shape.rectangle");
        assert_eq!(ids.len(), 2);
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.secondary_click_nth(Role::TREE_ITEM, 0);
        assert_eq!(panel.toggled(PAUSE), Some(Mixed::Same(false)), "nothing is paused yet");
        assert!(!panel.shows(RESUME_ALL), "there is nothing to resume");
        panel.click_menu_item(PAUSE);
        panel.frame();
        assert_eq!(panel.take_said().iter().filter(|said| *said == "Command type paused: Rectangle").count(), 1);
        assert_eq!(recorded_by_drawing(&panel), [0, 1], "only rectangles are left out");
        for both_paused in [false, true] {
            if both_paused {
                for id in &ids {
                    run(&mut panel.app(), "actionStudio.setPauseType", json!({ "id": id, "paused": true }));
                }
            }
            {
                let app = panel.app();
                let live = &app.session.active().unwrap().action_studio;
                assert!(live.find_entry(ids[0]).unwrap().pause_type);
                assert_eq!(live.find_entry(ids[1]).unwrap().pause_type, both_paused);
            }
            panel.frame();
            panel.secondary_click_nth(Role::TREE_ITEM, 1);
            assert_eq!(panel.toggled(PAUSE), Some(Mixed::Same(true)), "the second row shows the command type is paused");
            assert!(panel.shows(RESUME_ALL), "a paused command can be resumed with all others");
            panel.click_menu_item(PAUSE);
            panel.frame();
            assert_eq!(panel.take_said().iter().filter(|said| *said == "Command type no longer paused: Rectangle").count(), 1);
            assert_eq!(recorded_by_drawing(&panel), [1, 1], "rectangles are recorded again");
        }
    }

    #[test]
    fn resuming_a_command_type_keeps_the_newer_entry_at_the_history_limit() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        for x in [20, 90] {
            run(&mut app, "shape.rectangle", json!({ "x": x, "y": 20, "width": 60, "height": 60 }));
        }
        let ids = entry_ids(&app, "shape.rectangle");
        let (older, newer) = (ids[0], ids[1]);
        for id in [older, newer] {
            run(&mut app, "actionStudio.setPauseType", json!({ "id": id, "paused": true }));
        }
        run(&mut app, "actionStudio.move", json!({ "id": newer, "index": 0 }));
        run(&mut app, "actionStudio.setLimit", json!({ "limit": 1 }));
        assert_eq!(entry_ids(&app, "shape.rectangle"), [newer, older]);
        pause_type(&mut app, newer, false);
        assert_eq!(entry_ids(&app, "shape.rectangle"), [newer]);
        assert_eq!(
            app.ui.action_studio_ui.notice.as_deref(),
            Some("Command type no longer paused: Rectangle. Entries removed by the history limit: 1")
        );
    }

    /// A longer group name takes the list past its memory limit. The group ends with the second entry removed, which
    /// makes enough room.
    #[test]
    fn resuming_a_command_type_keeps_a_newer_entry_of_another_command() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        let live = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().action_studio);
        live.recording_paused = false;
        let mut record = |command: &str| live.record(command.into(), command.into(), json!({ "data": "" })).unwrap();
        let ids = [record("shape.rectangle"), record("shape.rectangle"), record("shape.rectangle"), record("shape.ellipse")];
        let group = live.group_onto(ids[1], ids[0]).unwrap();
        assert_eq!(live.group_onto(ids[2], ids[0]), Some(group));
        let fill = ActionStudio::MAX_BYTES - live.bytes() - 1024;
        assert!(live.set_params(ids[3], json!({ "data": "x".repeat(fill) })));
        for &id in &ids[..3] {
            assert!(live.set_pause_type(id, true));
        }
        assert!(live.rename(group, "n".repeat(8192)));
        assert_eq!(live.entry_count(), 4);

        pause_type(&mut app, ids[2], false);
        let left: Vec<u64> = all_entries(&app.session.active().unwrap().action_studio).map(|e| e.id).collect();
        assert_eq!(left, ids[2..]);
        assert_eq!(
            app.ui.action_studio_ui.notice.as_deref(),
            Some("Command type no longer paused: Rectangle. Entries removed by the history limit: 2")
        );
    }

    /// A picked color takes more memory than the hex code it replaces, and here takes the list past its limit.
    #[test]
    fn a_picked_color_says_what_the_history_limit_removed() {
        for (older, want) in [
            (Some("shape.rectangle"), "Color changed to #00FF00. Entries removed by the history limit: 1"),
            // The entry is the oldest one, so it goes itself.
            (None, "Entries removed by the history limit: 1"),
        ] {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
            let live = std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().action_studio);
            live.recording_paused = false;
            let mut record = |command: &str, params: Value| live.record(command.into(), command.into(), params).unwrap();
            if let Some(command) = older {
                record(command, json!({}));
            }
            let fill = record("paint.setFill", json!({ "color": "#ff0000" }));
            let newest = record("shape.ellipse", json!({ "data": "" }));
            let room = ActionStudio::MAX_BYTES - live.bytes();
            assert!(live.set_params(newest, json!({ "data": "x".repeat(room) })));
            let before = live.entry_count();

            let mut panel = Panel::new(app, show);
            panel.take_said();
            set_color(&mut panel.app(), fill, json!({ "color": [0.0, 1.0, 0.0] })).unwrap();
            assert_eq!(entries(&panel.app()), before - 1, "{older:?}");
            panel.frame();
            assert_eq!(panel.take_said(), [want], "{older:?}");
        }
    }

    #[test]
    fn unlocking_a_selection_keeps_the_newest_entry_at_the_history_limit() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        for x in [20, 90, 160] {
            run(&mut app, "shape.rectangle", json!({ "x": x, "y": 20, "width": 60, "height": 60 }));
        }
        let ids = entry_ids(&app, "shape.rectangle");
        let (oldest, middle, newest) = (ids[0], ids[1], ids[2]);
        let group = run(&mut app, "actionStudio.group", json!({ "id": newest, "target": oldest }))["group"].as_u64().unwrap();
        run(&mut app, "actionStudio.setLock", json!({ "items": [group, middle], "lock": "full" }));
        run(&mut app, "actionStudio.setLimit", json!({ "limit": 1 }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.app().ui.action_studio_ui.selection = Selection::new(vec![group, middle], Some(group), None);
        panel.frame();
        panel.click_role("Lock Selected Entries", Role::BUTTON);
        panel.frame();
        assert_eq!(entry_ids(&panel.app(), "shape.rectangle"), [newest], "the group with the oldest entry disbands around the newest");
        let removals = |panel: &mut Panel| -> Vec<String> {
            panel.take_said().into_iter().filter(|said| said.contains("removed by the history limit")).collect()
        };
        assert_eq!(removals(&mut panel), ["Entries removed by the history limit: 2"]);
        run(&mut panel.app(), "actionStudio.setLock", json!({ "id": newest, "lock": "full" }));
        set_lock(&mut panel.app(), json!({ "id": newest, "lock": "none" }));
        panel.frame();
        assert_eq!(removals(&mut panel), Vec::<String>::new(), "unlocking within the limit removes nothing");
    }

    #[test]
    fn resuming_all_command_types_says_what_the_history_limit_removed() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let id = entry_ids(&app, "shape.rectangle")[0];
        run(&mut app, "actionStudio.setPauseType", json!({ "id": id }));
        run(&mut app, "actionStudio.setLimit", json!({ "limit": 0 }));
        resume_types(&mut app);
        assert!(entry_ids(&app, "shape.rectangle").is_empty());
        assert_eq!(app.ui.action_studio_ui.notice.as_deref(), Some("No command types are paused. Entries removed by the history limit: 1"));
    }

    #[test]
    fn a_groups_menu_only_resumes_all_command_types() {
        let (mut app, group) = grouped_app();
        let first = app.session.active().unwrap().action_studio.find_group(group).unwrap().children[0].id;
        run(&mut app, "actionStudio.setPauseType", json!({ "id": first }));
        let mut panel = Panel::new(app, show);
        panel.frame();
        panel.secondary_click_nth(Role::TREE_ITEM, 0);
        assert!(!panel.shows("Pause Recording of This Command"), "a group records no command");
        panel.click_menu_item("Resume Recording All Command Types");
        panel.frame();
        assert_eq!(panel.take_said().iter().filter(|said| *said == "No command types are paused").count(), 1);
        assert_eq!(recorded_by_drawing(&panel), [1, 1], "every command is recorded again");
    }

    #[test]
    fn rows_of_a_paused_command_say_so_and_a_collapsed_group_says_it_for_them() {
        let (mut app, group) = grouped_app();
        run(&mut app, "shape.ellipse", json!({ "x": 20, "y": 90, "width": 60, "height": 60 }));
        let first = app.session.active().unwrap().action_studio.find_group(group).unwrap().children[0].id;
        run(&mut app, "actionStudio.setPauseType", json!({ "id": first }));
        let paused = |app: &VectorcraftApp| -> Vec<bool> {
            let st = app.session.active().unwrap();
            flatten(&st.action_studio, &st.doc, None).iter().map(|row| row.detail.contains("recording paused")).collect()
        };
        assert_eq!(paused(&app), [false, true, true, false], "both rectangles say it; the open group and the ellipse do not");
        run(&mut app, "actionStudio.setCollapsed", json!({ "id": group, "collapsed": true }));
        assert_eq!(paused(&app), [true, false], "the collapsed group says it");
    }

    #[test]
    fn dragging_multiple_rows_preserves_their_order() {
        let mut live = recording_live();
        let a = live.record("a".into(), "a".into(), json!({})).unwrap();
        let b = live.record("b".into(), "b".into(), json!({})).unwrap();
        let c = live.record("c".into(), "c".into(), json!({})).unwrap();
        let d = live.record("d".into(), "d".into(), json!({})).unwrap();
        let rows = flatten(&live, &Document::new(200.0, 200.0), None);
        // Drag [c, d] before a -> [c, d, a, b].
        let mv = craft::ui::contract::ReorderMove { key: c, keys: vec![c, d], to: 0, copy: false, parent: None };
        let mut sim = live.clone();
        for (_, p) in move_commands(&live, &rows, &mv) {
            sim.move_to(p["id"].as_u64().unwrap(), p["parent"].as_u64(), p["index"].as_u64().unwrap() as usize);
        }
        assert_eq!(sim.nodes.iter().map(LiveNode::id).collect::<Vec<_>>(), [c, d, a, b]);
        // Drag [a, b] after d -> [c, d, a, b].
        let mv = craft::ui::contract::ReorderMove { key: a, keys: vec![a, b], to: 2, copy: false, parent: None };
        let mut sim = live.clone();
        for (_, p) in move_commands(&live, &rows, &mv) {
            sim.move_to(p["id"].as_u64().unwrap(), p["parent"].as_u64(), p["index"].as_u64().unwrap() as usize);
        }
        assert_eq!(sim.nodes.iter().map(LiveNode::id).collect::<Vec<_>>(), [c, d, a, b]);
    }

    #[test]
    fn dragging_every_entry_of_a_locked_group_lands_them_together() {
        let mut live = recording_live();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| live.record(name.into(), name.into(), json!({})).unwrap());
        let group = live.group_onto(b, a).unwrap();
        live.set_lock(group, Lock::Full);
        live.set_locks(&[a, b], Lock::None).unwrap();
        let rows = flatten(&live, &Document::new(200.0, 200.0), None);
        // The list is (ab)cd; `to` counts the rows that stay: the group's header, c and d.
        let both = vec![a, b];
        let drags = [
            (both.clone(), 0, [a, b, c, d]),
            (both.clone(), 1, [a, b, c, d]),
            (both.clone(), 2, [c, a, b, d]),
            (both, 3, [c, d, a, b]),
            (vec![a, b, d], 0, [a, b, d, c]),
        ];
        for (keys, to, left) in drags {
            let mv = craft::ui::contract::ReorderMove { key: a, keys, to, copy: false, parent: None };
            let mut sim = live.clone();
            for (_, p) in move_commands(&live, &rows, &mv) {
                assert!(sim.move_to(p["id"].as_u64().unwrap(), p["parent"].as_u64(), p["index"].as_u64().unwrap() as usize));
            }
            assert_eq!(sim.nodes.iter().map(LiveNode::id).collect::<Vec<_>>(), left, "{:?} dropped at {to}", mv.keys);
        }
    }

    #[test]
    fn stepped_playback_advances_from_frame_loop_while_panel_is_hidden() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 10, "y": 10, "width": 20, "height": 20 }));
        let rect_entry = entry_ids(&app, "shape.rectangle")[0];
        let doc_key = app.session.active().map(|st| (st.uid, st.reverts)).unwrap();
        let before = app.session.active().unwrap().doc.layers[0].children().map_or(0, Vec::len);
        app.ui.action_playback.speed = PlaybackSpeed::Step;
        let mut panel = Panel::new(app, tick_playback);
        panel.app().ui.action_studio_ui.playing =
            Some(LivePlaying { document: doc_key, entries: vec![rect_entry, rect_entry], next: 0, due: 0.0, pause_pending: false });
        for _ in 0..4 {
            panel.frame();
        }
        assert!(panel.app().ui.action_studio_ui.playing.is_none(), "stepped playback finishes while hidden");
        let after = panel.app().session.active().unwrap().doc.layers[0].children().map_or(0, Vec::len);
        assert_eq!(after, before + 2, "both stepped entries played from frame loop");
        let both_played = played_text(2);
        assert_eq!(panel.take_said().iter().filter(|said| **said == both_played).count(), 1);
    }

    #[test]
    fn hotkeys_stay_silent_while_type_tool_or_dialog_has_keys() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        run(&mut app, "file.new", json!({ "width": 200, "height": 200 }));
        run(&mut app, "actionStudio.setRecording", json!({ "paused": false }));
        run(&mut app, "shape.rectangle", json!({ "x": 20, "y": 20, "width": 60, "height": 60 }));
        let rect_entry = entry_ids(&app, "shape.rectangle")[0];
        run(&mut app, "actionStudio.setHotkey", json!({ "id": rect_entry, "hotkey": "F9" }));
        // Activate the Type tool and click on the canvas to start editing text so
        // shortcuts::text_has_keys reports true.
        app.run("tool.select", json!({ "tool": "type" })).unwrap();
        let v = vectorcraft_engine::ViewInfo::default();
        app.session.pointer(&vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Down, 100.0, 100.0), v).unwrap();
        app.session.pointer(&vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Up, 100.0, 100.0), v).unwrap();
        assert!(app.session.tool_wants_text(), "Type tool is actively editing text");
        let before = app.session.active().unwrap().doc.layers[0].children().map_or(0, Vec::len);
        let mut panel = Panel::new(app, show);
        let key = |pressed| egui::Event::Key { key: egui::Key::F9, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        panel.frame_with(vec![key(true), key(false)]);
        let after = panel.app().session.active().unwrap().doc.layers[0].children().map_or(0, Vec::len);
        assert_eq!(after, before, "hotkey does not fire while Type tool wants text keys");
    }
}
