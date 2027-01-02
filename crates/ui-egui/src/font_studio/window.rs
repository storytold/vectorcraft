//! What the Create Font window shows: the preview and its sample, the settings on tabs, and the check and export row.

use craft::behavior::IconId;
use craft::theme::TypeRole;
use craft::theme::variant::{Emphasis, Variant};
use craft::ui::buttons::{IconButton, SplitButton};
use craft::ui::contract::{FieldLayout, Gap, PopupKind, Trigger};
use craft::ui::display::{Elide, Shade};
use craft::ui::layout::RowAlign;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::primitives::IconSpec;
use craft::ui::tabs::{Tab as TabItem, TabKind, TabStrip};
use serde_json::Value;

use super::*;

/// The tabs of the Create Font settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    #[default]
    Glyphs,
    Spacing,
    Kerning,
    Style,
    Features,
    Info,
}

/// The tabs with their English names, in the order shown.
const TABS: [(Tab, &str); 6] = [
    (Tab::Glyphs, tl_later!("Glyphs")),
    (Tab::Spacing, tl_later!("Spacing")),
    (Tab::Kerning, tl_later!("Kerning")),
    (Tab::Style, tl_later!("Style")),
    (Tab::Features, tl_later!("Features")),
    (Tab::Info, tl_later!("Info")),
];

/// The formats of the Export format menu, in the order shown.
const EXPORTS: [&str; 11] = ["ttf", "otf", "woff", "woff2", "svg", "ufoz", "png", "pdf", "web", "ttc", "otc"];

/// The width of the contents under which the preview is lower and the install status takes a line above the buttons.
pub(super) const NARROW: f32 = 480.;

/// The width of the contents when the window opens, or the room the app's window has for them: more than [`NARROW`], also
/// beside a scroll bar.
pub(super) const OPENING: f32 = NARROW + 20.;

/// The lines the sample field grows to before it scrolls.
const SAMPLE_LINES: usize = 3;

/// What the Create Font window shows while the app runs. Each drawing keeps its own settings; the tab stays when the
/// active drawing changes.
#[derive(Clone, Debug, Default)]
pub(crate) struct View {
    /// The tab shown.
    pub(crate) tab: Tab,
    /// The drawings the Auto Space and Kern command was chosen for. A request waits until the window shows its drawing,
    /// and is dropped when the window or the drawing is closed.
    pub(super) auto_kern: std::collections::BTreeSet<u64>,
}

/// The heights of the parts of the window in its last frame; zero before the first one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Parts {
    /// The sample, the preview and the tabs.
    header: f32,
    /// The settings on the tab shown.
    content: f32,
    /// The results of the last action, and the check and export row.
    footer: f32,
    /// Whether the header and the footer stayed in place.
    pinned: bool,
    /// Whether the parts became taller than in the frame before while the header and the footer stayed in place.
    grew: bool,
}

impl Parts {
    /// Whether all parts scroll together in a window that shows `room` points of them, with `gap` points between two
    /// parts: the header and the footer would leave the settings less than half of it. Otherwise the header and the
    /// footer stay in place.
    fn scroll_together(self, room: f32, gap: f32) -> bool {
        let pinned = self.header + self.footer + 2. * gap;
        self.footer <= 0. || (pinned + self.content > room + 1. && 2. * pinned > room)
    }
}

/// What the scrolling part of the window measured.
pub(super) struct Scrolled {
    /// The size of everything in it.
    pub(super) content: egui::Vec2,
    /// The part of it that shows.
    pub(super) inner: egui::Rect,
}

/// What the user asked for in a frame. The window does it once its layout ends.
#[derive(Default)]
pub(super) struct Asked {
    /// Whether to draw the preview.
    pub(super) preview: bool,
    /// The font action to run.
    pub(super) action: Option<&'static str>,
    /// Whether to import the chosen glyphs, or to close Import Fonts.
    pub(super) import: Option<import_fonts::Asked>,
    /// The index of an artboard to go to.
    pub(super) jump: Option<usize>,
    /// A character to add an artboard for.
    pub(super) add: Option<char>,
    /// Whether to assign the selected glyph artboards.
    pub(super) assign: bool,
    /// Whether to make characters of the selected art.
    pub(super) add_art: bool,
    /// What to do with the installed font, and who asked.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) install: Option<(install::Asked, crate::font_downloads::Caller)>,
}

/// The Create Font window's contents for one frame.
pub(super) struct Contents<'a> {
    /// The active drawing's font settings.
    pub(super) s: &'a mut Studio,
    /// The app's UI state.
    pub(super) state: &'a mut crate::state::UiState,
    /// The active drawing, if any.
    pub(super) st: Option<&'a vectorcraft_engine::DocState>,
    /// How many artboards the Artboard tool has selected.
    pub(super) picked: usize,
    /// The view's active artboard.
    pub(super) active_board: Option<&'a vectorcraft_doc::Artboard>,
    /// The language of the window.
    pub(super) lang: crate::i18n::Lang,
    /// Whether preview jobs run inline.
    pub(super) manual_preview: bool,
    /// Whether a folder dialog can open.
    pub(super) picks_folders: bool,
    /// What the controls of the installed font show; `None` hides them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) install: Option<install::Shown>,
    /// Where the body shows a message that is new in this frame.
    pub(super) new_message: Option<egui::Rect>,
    /// The actions requested in this frame.
    pub(super) asked: Asked,
}

/// Shows `add` in `scroll`, a view as wide as `ui`, with the scroll bar in the dialog's padding beside it. The bar covers
/// neither the last letters of the grid nor a button, and the settings keep their width whether or not it shows.
/// `fill` keeps the view as high as it may be where the settings are shorter.
pub(super) fn scroll_beside_bar(ui: &mut egui::Ui, scroll: egui::ScrollArea, fill: bool, add: impl FnOnce(&mut egui::Ui)) -> Scrolled {
    let bar = ui.spacing().scroll;
    let room = bar.bar_inner_margin + bar.bar_width + bar.bar_outer_margin;
    let (body, clip) = (ui.available_rect_before_wrap(), ui.clip_rect());
    let mut view = body;
    if ui.style().right_to_left {
        view.min.x -= room;
    } else {
        view.max.x += room;
    }
    // The view takes in the bar, so that the wheel scrolls over it too. The dialog clips its body at the settings' edges.
    let mut beside = ui.new_child(egui::UiBuilder::new().max_rect(view));
    beside.set_clip_rect(clip.expand2(egui::vec2(room, 0.)));
    let shown = scroll.auto_shrink([false, !fill]).show(&mut beside, |ui| {
        let place = egui::Rect::from_x_y_ranges(body.x_range(), ui.max_rect().y_range());
        let settings = ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
            ui.set_clip_rect(ui.clip_rect().intersect(clip));
            add(ui);
        });
        settings.response.rect.width()
    });
    let content = egui::vec2(shown.inner, shown.content_size.y);
    // Beside the settings, the bar takes no room from the dialog.
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(body.min, egui::vec2(content.x, shown.inner_rect.height())));
    Scrolled { content, inner: shown.inner_rect }
}

/// Whether this pass draws, and does not only measure.
pub(super) fn painted(ui: &egui::Ui) -> bool {
    !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx())
}

/// Why the characters entered in `studio` cannot be assigned to the `picked` artboards selected with the Artboard tool, in
/// `lang`, for a drawing with the character sequence `saved_sequence` in its settings.
fn assign_refusal(lang: crate::i18n::Lang, studio: &Studio, saved_sequence: &str, picked: usize) -> Option<String> {
    let tr = |text: &'static str| crate::i18n::tr(lang, text);
    let entered = studio.assign_characters.chars().count();
    if !studio.sequence.is_empty() && studio.sequence != saved_sequence {
        Some(tr("Clear or save the character sequence before assigning glyphs.").to_owned())
    } else if !saved_sequence.is_empty() && !studio.assign_use_names {
        Some(tr("Convert the saved character sequence to artboard names first.").to_owned())
    } else if picked == 0 {
        Some(tr("Select artboards with the Artboard tool.").to_owned())
    } else if picked != entered {
        let counts = [("artboards", picked.to_string()), ("characters", entered.to_string())];
        let counts = counts.each_ref().map(|(key, count)| (*key, count.as_str()));
        Some(crate::i18n::fmt(tr("Selected artboards: {artboards}. Characters entered: {characters}."), &counts))
    } else if studio.unread.is_some() {
        Some(tr("Save the settings before you assign characters.").to_owned())
    } else {
        None
    }
}

impl Contents<'_> {
    /// Lays the window out: the header and the footer stay in place while the settings scroll between them, or
    /// everything scrolls together where the window is too short for that ([`Parts::scroll_together`]). Import Fonts takes
    /// the place of all of them while it is open.
    pub(super) fn show(&mut self, ui: &mut egui::Ui) -> Scrolled {
        // The view ends where the dialog shows its body, so a control scrolled into the view is in sight.
        let bottom = ui.clip_rect().bottom();
        let room = (bottom - ui.max_rect().top()).max(0.);
        let gap = ui.spacing().item_spacing.y;
        let painted = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
        let mut parts = Parts::default();
        let scroll = egui::ScrollArea::vertical();
        let scrolled = if self.state.font_import.is_some() {
            // The settings keep their measured parts for when they show again.
            parts = self.s.parts;
            self.import_fonts(ui, bottom)
        } else if self.st.is_none() {
            let scroll = scroll.id_salt("create-font-body").max_height(room).min_scrolled_height(room.min(64.));
            scroll_beside_bar(ui, scroll, false, |ui| {
                self.region(ui, "import", Self::no_drawing);
                self.show_new_message(ui);
                reveal_focused(ui, self.s);
            })
        } else if !painted || self.s.parts.scroll_together(room, gap) {
            let scroll = scroll.id_salt("create-font-body").max_height(room).min_scrolled_height(room.min(64.));
            if painted && self.s.parts.grew {
                // The view takes the place it had the last time all parts scrolled together, which can be away from the
                // control in use.
                self.s.reveal = ui.memory(|memory| memory.focused()).map(|id| super::FocusReveal { id, last_attempt: None });
            }
            scroll_beside_bar(ui, scroll, false, |ui| {
                parts.header = self.region(ui, "header", |contents, ui| contents.header(ui, true));
                parts.content = self.tab(ui);
                parts.footer = self.region(ui, "footer", |contents, ui| contents.footer(ui, true));
                self.show_new_message(ui);
                reveal_focused(ui, self.s);
            })
        } else {
            parts.pinned = true;
            parts.header = self.region(ui, "header", |contents, ui| contents.header(ui, false));
            let room = (bottom - ui.cursor().top() - self.s.parts.footer - gap).max(0.);
            // The view keeps its height where the settings are shorter, so the footer stays at the window's bottom.
            let scroll = scroll.id_salt(("create-font-settings", self.tab_name())).max_height(room).min_scrolled_height(room.min(64.));
            let scrolled = scroll_beside_bar(ui, scroll, true, |ui| {
                parts.content = self.tab(ui);
                reveal_focused(ui, self.s);
            });
            parts.footer = self.region(ui, "footer", |contents, ui| contents.footer(ui, false));
            let last = self.s.parts;
            parts.grew = last.pinned && parts.header + parts.content + parts.footer > last.header + last.content + last.footer + 1.;
            scrolled
        };
        if painted {
            self.s.body_scroll.end_frame(ui);
        }
        if painted && parts != self.s.parts {
            self.s.parts = parts;
            ui.ctx().request_repaint();
        } else if parts.pinned && self.state.font_import.is_none() {
            // The header and the footer kept their places with a new message in them, so it needs no scroll.
            self.state.scroll_to_font_import_error = false;
            self.s.show_message = None;
        }
        scrolled
    }

    /// Shows `add` with ids that depend only on the drawing and `name`, so a control keeps its state and the focus
    /// when its part of the window moves in or out of the scrolling view. → its height.
    pub(super) fn region(&mut self, ui: &mut egui::Ui, name: &'static str, add: impl FnOnce(&mut Self, &mut egui::Ui)) -> f32 {
        let id = egui::Id::unique(("create-font", self.st.map(|st| st.uid), name));
        ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| add(self, ui)).response.rect.height()
    }

    /// Translates the English text for the window.
    fn tr(&self, text: &'static str) -> &'static str {
        crate::i18n::tr(self.lang, text)
    }

    /// The English name of the tab shown.
    fn tab_name(&self) -> &'static str {
        TABS.iter().find(|(tab, _)| *tab == self.state.font_studio_view.tab).map_or("", |(_, name)| *name)
    }

    /// Create Font without a drawing: how to start.
    fn no_drawing(&mut self, ui: &mut egui::Ui) {
        self.first_letter(ui);
        self.panel_error(ui, true);
        self.messages(ui, true);
    }

    /// The part above the settings: an import or export error, the preview with its sample under it, and the tabs.
    fn header(&mut self, ui: &mut egui::Ui, scrolls: bool) {
        self.panel_error(ui, scrolls);
        if let Some(error) = &self.s.unread {
            show_error(ui, self.lang, error);
            Text::new(self.tr("This window shows the default settings. Save Settings replaces the saved ones.")).show(ui);
        }
        let label = self.tr("Sample");
        let hint = self.tr("The preview shows up to 80 characters per line.");
        let before = self.s.sample.clone();
        Stack::new().fill_width().gap(Gap::Inline).show(ui, |ui, _| {
            preview_well::show(ui, self.tr("Font preview"), self.s.live.shown.as_ref());
            let sample = TextField::new(label, Bind::bound(&mut self.s.sample)).lines(1).max_lines(SAMPLE_LINES);
            let sample = sample.leading(IconSpec::svg(IconId::new("text"))).placeholder(label).sizing(Sizing::FillWidth);
            sample.tab_inserts(false).escape_keeps().limit(None).tooltip(hint).show(ui);
        });
        if self.s.sample != before {
            self.s.settings_changed();
        }
        if self.manual_preview && Button::new(self.tr("Preview")).show(ui).clicked() {
            self.asked.preview = true;
        }
        self.preview_note(ui);
        self.tabs(ui);
    }

    /// The error of a font's import, or of an export that could not be saved. A new one scrolls into view where it
    /// `scrolls`, also when the focused control was still scrolling into view.
    pub(super) fn panel_error(&mut self, ui: &mut egui::Ui, scrolls: bool) {
        let painted = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
        let scroll_to_error = painted && scrolls && std::mem::take(&mut self.state.scroll_to_font_import_error);
        let Some(error) = &self.state.font_import_error else { return };
        let response = show_error_text(ui, panel_error_text(self.lang, self.state.font_import_error_export, error));
        if scroll_to_error {
            self.scroll_to_message(response.rect);
        }
    }

    /// Brings the new message at `rect` into view once the body is laid out ([`Self::show_new_message`]), in place of the
    /// focused control. Of two new messages, the lower one counts.
    fn scroll_to_message(&mut self, rect: egui::Rect) {
        self.s.reveal = None;
        self.new_message = Some(rect);
    }

    /// Scrolls the start of a new message to the top of the view. It runs after the parts of the body `ui`, so the message
    /// takes the place of a result or a letter that starts a scroll in the same frame. A view that shows the message and
    /// is not scrolling stays. One that still scrolls to a control, a letter, a result or an earlier message could move
    /// the message out of sight, so it scrolls to this message instead. During a scroll, egui ends a new one without an
    /// alignment short of its target by the last step of the scroll in progress, and an aligned one at the exact place.
    /// The view only scrolls up and down, so a message wider than the view, or one a fraction of a point past its edge,
    /// is in sight too.
    pub(super) fn show_new_message(&mut self, ui: &egui::Ui) {
        let Some(rect) = self.new_message.take() else { return };
        let view = ui.clip_rect().expand(0.5);
        if self.s.body_scroll.running() || rect.top() < view.top() || rect.bottom() > view.bottom() {
            self.s.body_scroll.start(ui, rect, Some(egui::Align::Min));
        }
    }

    /// Shows why the settings could not be drawn; the last picture stays in the well. Where the preview waits for its
    /// button, an error shows only for the settings it was drawn with. Without an error, says which letters of the picture
    /// are not drawn yet.
    fn preview_note(&self, ui: &mut egui::Ui) {
        let live = &self.s.live;
        if let Some(error) = live.error.as_ref().filter(|_| live.settled || !self.manual_preview) {
            let notice = Notice::new(Tone::Neutral, error_text(self.lang, error)).layout(NoticeLayout::Inline);
            notice.announce(Politeness::Polite).show(ui);
        } else if let Some(undrawn) = live.shown.as_ref().and_then(|picture| picture.undrawn.as_ref()) {
            Text::new(undrawn.text(self.lang)).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
        }
    }

    /// Shows the settings tabs and picks the active tab, also from the More tabs menu, which lists every tab where the
    /// strip is too narrow for them all.
    fn tabs(&mut self, ui: &mut egui::Ui) {
        let keys: [usize; TABS.len()] = std::array::from_fn(|index| index);
        let lang = self.lang;
        // The menu names its rows with this text.
        let source = keyed(&keys, |key: &usize| *key).with_text(|key| std::borrow::Cow::Borrowed(crate::i18n::tr(lang, TABS[*key].1)));
        let shown = TABS.iter().position(|(tab, _)| *tab == self.state.font_studio_view.tab).unwrap_or(0);
        let strip = TabStrip::new(self.tr("Font settings")).kind(TabKind::Text).shown(shown);
        let out = strip.show_items(ui, &source, &mut |key, _| TabItem::new(self.tr(TABS[*key].1)));
        let picked = out.picked.or_else(|| crate::panels::learn::picked(out.response.events));
        if let Some((tab, _)) = picked.and_then(|index| TABS.get(index)) {
            self.state.font_studio_view.tab = *tab;
        }
    }

    /// The settings on the tab shown, then the results of a check or a spacing proof. → their height.
    fn tab(&mut self, ui: &mut egui::Ui) -> f32 {
        let tab = self.state.font_studio_view.tab;
        self.region(ui, self.tab_name(), |contents, ui| {
            let Some(st) = contents.st else { return };
            let changed = match tab {
                Tab::Glyphs => contents.glyphs(ui, st),
                Tab::Spacing => contents.spacing(ui, st),
                Tab::Kerning => contents.kerning(ui, st),
                Tab::Style => contents.style(ui, st),
                Tab::Features => contents.features(ui, st),
                Tab::Info => contents.info(ui),
            };
            if changed {
                contents.s.settings_changed();
            }
            contents.results(ui);
        })
    }

    /// The Glyphs tab: the letters of the font, its family, and the characters its artboards draw. → whether a setting
    /// changed.
    fn glyphs(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) -> bool {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        self.letters(ui, st);
        let mut changed = false;
        let s = &mut *self.s;
        // A font needs a name, so the section with the field is open until it has one.
        let unnamed = s.family.trim().is_empty();
        section_from(ui, tr("Family and characters"), unnamed, |ui| {
            Text::new(tr("Draw one glyph with closed paths on each artboard.")).show(ui);
            Text::new(tr("The artboard width is the default advance.")).show(ui);
            Text::new(tr("Name the artboards A, B or U+0043, or enter the characters in order.")).show(ui);
            FieldGroup::new(tr("Glyphs")).show(ui, |ui, _| {
                field_pair(ui, "family-characters", |ui| {
                    changed |= wide_text(ui, tr("Family"), 1, &mut s.family).1;
                    changed |= wide_text(ui, tr("Characters"), 1, &mut s.sequence).1;
                });
            });
        });
        self.asked.add_art |= add_art::button(ui, !st.selection.objects.is_empty());
        self.assign_artboards(ui, st);
        if changed {
            self.s.settings_changed();
        }
        let (jump, add) = coverage_ui(ui, self.s, &st.doc, &FrameGlyphMapping::new(), lang);
        self.asked.jump = self.asked.jump.or(jump);
        self.asked.add = self.asked.add.or(add);
        let mut changed = false;
        section(ui, tr("Glyph components and anchors"), |ui| {
            let f = &mut self.s.features;
            changed |= wide_text(ui, tr("Components (Á=A+´@300:720)"), 2, &mut f.components).1;
            field_pair(ui, "anchors", |ui| {
                changed |= wide_text(ui, tr("Base anchors (A=top:300:700)"), 2, &mut f.base_anchors).1;
                changed |= wide_text(ui, tr("Mark anchors (choose top or bottom)"), 2, &mut f.mark_anchors).1;
            });
            Text::new(tr("Use @anchor to align a mark to the first component's matching base anchor.")).show(ui);
            Text::new(tr(
                "To stack marks, give the lower combining mark a matching base anchor as well as its mark anchor. @anchor then uses that mark.",
            ))
            .show(ui);
            Text::new(tr("Composed glyphs use the first component's advance and metrics.")).show(ui);
        });
        changed
    }

    /// Shows the controls for assigning glyph artboards.
    fn assign_artboards(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let saved = st.doc.unknown.get(KEY);
        let picked = self.picked;
        let s = &mut *self.s;
        let assign = &mut self.asked.assign;
        section(ui, tr("Assign glyph artboards"), |ui| {
            Text::new(tr("Enter one character for each selected artboard, in document order.")).show(ui);
            pending_text(ui, tr("Characters to assign"), &mut s.assign_characters);
            let saved_sequence = saved.and_then(|settings| settings.get("sequence")).and_then(Value::as_str).unwrap_or("");
            if !saved_sequence.is_empty() {
                Checkbox::new(Bind::bound(&mut s.assign_use_names)).label(tr("Convert the saved character sequence to artboard names")).show(ui);
            }
            let saved_fitted = saved.map(|settings| settings.get("autoSpace").and_then(Value::as_bool).unwrap_or(false));
            if saved_fitted.is_some_and(|fitted| fitted != s.auto_space) {
                let note = if s.auto_space {
                    tr("Changing the glyph mapping saves fitted spacing with the saved margin.")
                } else {
                    tr("Changing the glyph mapping saves fixed spacing.")
                };
                Notice::new(Tone::Neutral, note).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
            let saved_number = |key: &str, default: u64| saved.and_then(|settings| settings.get(key)).and_then(Value::as_u64).unwrap_or(default);
            let draft_metrics =
                saved_number("margin", 50) != u64::from(s.margin) || saved_number("baseline", 800) != u64::from(s.baseline.unwrap_or(800));
            if s.auto_space && draft_metrics {
                let note = if saved.is_some() {
                    tr("Assigning checks fitted advances with the saved margin and baseline. Save Settings to check with the values shown.")
                } else {
                    tr("Assigning checks fitted advances with the default margin of 50 and baseline of 800 until settings are saved.")
                };
                Notice::new(Tone::Neutral, note).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
            }
            let refusal = assign_refusal(lang, s, saved_sequence, picked);
            if let Some(reason) = &refusal {
                Text::new(reason.clone()).shade(Shade::Muted).show(ui);
            }
            *assign = button_unless(tr("Assign characters"), refusal).show(ui).clicked();
            if let Some((revision, count, unchecked)) = &s.assigned_artboards
                && *revision == st.revision
            {
                let mut message = format!("{} {count}", tr("Glyph artboards renamed"));
                let mut tone = Tone::Good;
                if !unchecked.is_empty() {
                    message = format!("{message}\n{} {unchecked}", tr("Check the fitted advances for unfinished glyphs after drawing."));
                    tone = Tone::Neutral;
                }
                // As with the character set notice, each assignment is announced once by the pass that shows it.
                if s.assigned_announce && !craft::ui::runtime::measure::active(ui.ctx()) {
                    s.assigned_announce = false;
                    announce(ui.ctx(), message.clone(), Politeness::Polite);
                }
                Notice::new(tone, message).layout(NoticeLayout::Inline).show(ui);
            }
        });
    }

    /// The Spacing tab: the baseline, the margins, and the metrics of the font and of its glyphs. → whether a setting
    /// changed.
    fn spacing(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) -> bool {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let s = &mut *self.s;
        let mut changed = false;
        FieldGroup::new(tr("Spacing")).show(ui, |ui, _| {
            changed |= captioned_slider(ui, s.baseline.get_or_insert(800), 0..=1000, tr("Baseline from top (1,000 units)"));
            let fitted = s.auto_space;
            Checkbox::new(Bind::bound(&mut s.auto_space)).label(tr("Fit margins to visible outlines")).show(ui);
            changed |= s.auto_space != fitted;
            if s.auto_space {
                changed |= captioned_slider(ui, &mut s.margin, 0..=500, tr("Margin on each side"));
            }
        });
        if s.auto_space && !s.features.glyph_metrics.is_empty() {
            Text::new(tr("Custom glyph metrics override margin fitting. Reset a glyph's metrics to use the fitted margins.")).show(ui);
        }
        section(ui, tr("Font metrics"), |ui| {
            Checkbox::new(Bind::bound(&mut self.state.view.font_metric_guides)).label(tr("Show Font Metric Guides")).show(ui);
            let baseline = s.baseline.unwrap_or(800) as i16;
            let metrics = &mut s.features.font_metrics;
            field_pair(ui, "font-metrics", |ui| {
                for (caption, field, initial, range) in [
                    (tl_later!("Ascender"), &mut metrics.ascent, baseline, 0..=16000),
                    (tl_later!("Descender"), &mut metrics.descent, baseline - 1000, -16000..=0),
                    (tl_later!("Cap height"), &mut metrics.cap_height, 700, 1..=16000),
                    (tl_later!("X-height"), &mut metrics.x_height, 500, 1..=16000),
                ] {
                    list_row(ui, caption, |ui| {
                        let mut enabled = field.is_some();
                        Checkbox::new(Bind::bound(&mut enabled)).label(tr(caption)).show(ui);
                        if enabled != field.is_some() {
                            *field = enabled.then_some(initial.clamp(*range.start(), *range.end()));
                            changed = true;
                        }
                        if let Some(value) = field {
                            changed |= number_field(ui, tr(caption), value, range.clone()).1;
                        }
                    });
                }
                list_row(ui, "Line gap", |ui| changed |= captioned_number(ui, tr("Line gap"), &mut metrics.line_gap, 0..=16000));
                list_row(ui, "Space advance", |ui| changed |= captioned_number(ui, tr("Space advance"), &mut metrics.space_advance, 0..=16000));
            });
            let line_height =
                i32::from(metrics.ascent.unwrap_or(baseline)) - i32::from(metrics.descent.unwrap_or(baseline - 1000)) + i32::from(metrics.line_gap);
            Notice::new(Tone::Neutral, format!("{} {line_height}", tr("Line height in font units")))
                .layout(NoticeLayout::Inline)
                .announce(Politeness::Polite)
                .show(ui);
        });
        section(ui, tr("Glyph metrics"), |ui| {
            let label = tr("Character for custom metrics");
            Text::new(label).show(ui);
            let (mut character, mut set) = (egui::Id::NULL, false);
            list_row(ui, "custom-metrics", |ui| {
                character = TextField::new(label, Bind::bound(&mut s.metric_character)).limit(None).escape_keeps().show(ui).response.id;
                set |= Button::new(tr("Set custom metrics")).show(ui).clicked();
            });
            if set {
                match s.set_custom_metrics(&st.doc) {
                    Ok(()) => changed = true,
                    Err(error) => {
                        s.fail(error);
                        s.outline_error = None;
                    }
                }
            }
            let mut remove = None;
            control_list(ui, "imported-glyph-metrics", 170., |ui, view| {
                for (ch, metrics) in &mut s.features.glyph_metrics {
                    list_row(ui, *ch, |ui| {
                        Text::new(ch.to_string()).show(ui);
                        let label = format!("{} {ch}", tr("Advance"));
                        changed |= listed_number(ui, view, [&label; 2], &mut metrics.advance, 0..=16000);
                        let label = format!("{} {ch}", tr("Left bearing"));
                        changed |= listed_number(ui, view, [&label; 2], &mut metrics.left_bearing, -16000..=16000);
                        let reset = Button::new(format!("{} {ch}", tr("Reset metrics"))).show(ui);
                        reveal_in_list(&reset, view);
                        if reset.clicked() {
                            remove = Some((*ch, reset.has_focus()));
                        }
                    });
                }
            });
            if let Some((ch, had_focus)) = remove {
                s.features.glyph_metric_links.remove(&ch);
                s.features.glyph_metrics.remove(&ch);
                if had_focus {
                    focus::request(ui.ctx(), FocusTarget::Id(character));
                }
                changed = true;
            }
        });
        changed |= linked_metrics_ui(ui, s, &mut self.asked.action, lang);
        changed | vertical_writing::show(ui, s, &st.doc, lang)
    }

    /// The Kerning tab: Auto Space and Kern, the list of pairs, suggestions for it, and its editors. → whether a setting changed.
    fn kerning(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) -> bool {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let s = &mut *self.s;
        let action = &mut self.asked.action;
        let mut changed = auto_kern::show(ui, s, action, lang);
        FieldGroup::new(tr("Kerning")).show(ui, |ui, _| {
            changed |= wide_text(ui, tr("Kerning (AV -60, To -30)"), 1, &mut s.pairs).1;
        });
        captioned_slider(ui, s.gap.get_or_insert(50), 0..=500, tr("Target gap"));
        if Button::new(tr("Suggest Kerning")).show(ui).clicked() {
            *action = Some("kern");
        }
        Text::new(tr("Suggestions use the first 80 characters before substitutions and keep existing pairs.")).show(ui);
        changed |= kerning_ui(ui, s, &st.doc, &FrameGlyphMapping::new(), lang);
        section(ui, tr("Apply kerning to groups"), |ui| {
            field_pair(ui, "kerning-groups", |ui| {
                wide_text(ui, tr("Left characters"), 1, &mut s.kern_left);
                wide_text(ui, tr("Right characters"), 1, &mut s.kern_right);
            });
            let caption = tr("Kerning adjustment in font units");
            Field::new(caption).layout(FieldLayout::Above).show(ui, |ui, _| {
                list_row(ui, "kerning-group-amount", |ui| {
                    number_field(ui, caption, &mut s.kern_delta, i16::MIN..=i16::MAX);
                    if Button::new(tr("Set all combinations")).show(ui).clicked() {
                        *action = Some("kern-group");
                    }
                });
            });
        });
        changed |= kerning_classes::show(ui, s, &st.doc, lang);
        changed
    }

    /// The Style tab: the family style, the masters, instances and axes, and the color layers. → whether a setting
    /// changed.
    fn style(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) -> bool {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let s = &mut *self.s;
        let mut changed = false;
        section_from(ui, tr("Family style"), true, |ui| {
            let entries = [Style::Regular, Style::Italic, Style::Bold, Style::BoldItalic].map(|style| Entry::new(style, tr(style.label())));
            field_pair(ui, "family-style", |ui| {
                let style = wide_select(ui, tr("Style"), &s.features.style, &entries).unwrap_or(s.features.style);
                if style != s.features.style {
                    s.features.style = style;
                    if matches!(style, Style::Regular | Style::Bold) {
                        s.features.italic_angle = 0;
                    } else {
                        s.features.slant_axis = false;
                    }
                    changed = true;
                }
                if matches!(style, Style::Italic | Style::BoldItalic) {
                    field_cell(ui, "italic-angle", |ui| {
                        changed |= captioned_number(ui, tr("Italic angle in degrees"), &mut s.features.italic_angle, -45..=45);
                    });
                }
            });
            if !s.features.weight_masters.is_empty() || !s.features.intermediate_masters.is_empty() {
                Text::new(tr("Named weight instances")).show(ui);
                let weight = s.instance_weight.get_or_insert(700);
                field_pair(ui, "weight-instance", |ui| {
                    field_cell(ui, "weight", |ui| {
                        captioned_number(ui, tr("Weight"), weight, 401..=900);
                    });
                    wide_text(ui, tr("Style name"), 1, &mut s.instance_name);
                });
                if Button::new(tr("Set instance")).enabled(!s.instance_name.trim().is_empty()).show(ui).clicked() {
                    s.features.weight_instances.insert(*weight, s.instance_name.trim().to_owned());
                    changed = true;
                }
                if (401..900).contains(weight) {
                    let mut rules = s.features.intermediate_masters.get(weight).cloned().unwrap_or_default();
                    let label = tr("Intermediate master rules at this weight (A=B)");
                    if ui.push_id(*weight, |ui| wide_text(ui, label, 1, &mut rules).1).inner {
                        if rules.trim().is_empty() {
                            s.features.intermediate_masters.remove(weight);
                        } else {
                            s.features.intermediate_masters.insert(*weight, rules);
                        }
                        changed = true;
                    }
                }
            }
            let mut remove = None;
            for (weight, name) in &s.features.weight_instances {
                button_row(ui, ("weight-instance", *weight), &format!("{weight} {name}"), |ui| {
                    let button = Button::new(format!("{} {weight} {name}", tr("Remove instance"))).painted(tr("Remove instance"));
                    if button.id_salt(("remove-instance", *weight)).show(ui).clicked() {
                        remove = Some(*weight);
                    }
                });
            }
            if let Some(weight) = remove {
                s.features.weight_instances.remove(&weight);
                changed = true;
            }
            let mut remove_master = None;
            for (weight, rules) in &s.features.intermediate_masters {
                button_row(ui, ("intermediate-master", *weight), &format!("{weight} {rules}"), |ui| {
                    let button = Button::new(format!("{} {weight}", tr("Remove master"))).painted(tr("Remove master"));
                    if button.id_salt(("remove-master", *weight)).show(ui).clicked() {
                        remove_master = Some(*weight);
                    }
                });
            }
            if let Some(weight) = remove_master {
                s.features.intermediate_masters.remove(&weight);
                changed = true;
            }
            changed |= captioned_check(ui, tr("Width axis"), true, &mut s.features.width_axis);
            if s.features.width_axis {
                changed |= captioned_slider(ui, &mut s.features.preview_width, 75..=100, tr("Preview width (%)"));
            }
            let upright = matches!(s.features.style, Style::Regular | Style::Bold);
            let slants = upright || s.features.slant_axis;
            changed |= captioned_check(ui, tr("Slant axis"), slants, &mut s.features.slant_axis);
            if !upright {
                Text::new(tr("The slant axis requires upright base outlines.")).show(ui);
            }
            if s.features.slant_axis {
                changed |= captioned_slider(ui, &mut s.features.preview_slant, -12..=0, tr("Preview slant (degrees)"));
            }
        });
        let layers = format!("{} · C@gradient", tr("Color layers (A=B#FF0000+C#0066FF)"));
        let f = &mut s.features;
        changed |= wide_text(ui, tr("Weight masters (A=B)"), 1, &mut f.weight_masters).1;
        if !f.weight_masters.is_empty() {
            Text::new(tr("Match the regular and heavy outlines point for point. Export variable fonts as TTF, OTF, WOFF or WOFF2.")).show(ui);
            changed |= captioned_slider(ui, &mut f.preview_weight, 400..=900, tr("Preview weight"));
        }
        changed |= optical_masters::show(ui, s, lang);
        changed |= wide_text(ui, &layers, 1, &mut s.features.layers).1;
        changed |= edit_palettes(ui, s, &st.doc, lang);
        let f = &s.features;
        if !f.weight_masters.trim().is_empty() || !f.intermediate_masters.is_empty() || !f.location_masters.is_empty() {
            let (inspect, jump) = s.master_view.show(ui, lang);
            if inspect {
                self.asked.action = Some("master-view");
            }
            self.asked.jump = self.asked.jump.or(jump);
        }
        changed
    }

    /// The Features tab: the OpenType substitutions, and the feature file that exchanges them. → whether a setting
    /// changed.
    fn features(&mut self, ui: &mut egui::Ui, st: &vectorcraft_engine::DocState) -> bool {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let s = &mut *self.s;
        let action = &mut self.asked.action;
        let mut changed = false;
        section_from(ui, tr("OpenType features"), true, |ui| {
            Text::new(tr("Map each source and replacement to an artboard. Separate rules with commas.")).show(ui);
            list_row(ui, "feature-files", |ui| {
                if Button::new(tr("Import Feature File…")).show(ui).clicked() {
                    *action = Some("fea-import");
                }
                if Button::new(tr("Export Feature File…")).show(ui).clicked() {
                    *action = Some("fea-export");
                }
            });
            let f = &mut s.features;
            changed |= wide_text(ui, tr("Ligature carets in font units (ﬃ=200+400)"), 1, &mut f.ligature_carets).1;
            field_pair(ui, "ligatures", |ui| {
                changed |= wide_text(ui, tr("Ligatures (fi=ﬁ)"), 1, &mut f.ligatures).1;
                changed |= wide_text(ui, tr("Alternates (A=BC)"), 1, &mut f.alternates).1;
            });
            if !f.alternates.is_empty() {
                changed |= captioned_slider(ui, &mut f.preview_alternate, 0..=32, tr("Preview alternate (0 for original)"));
            }
            section(ui, tr("Small caps, fractions and contextual alternates"), |ui| {
                field_pair(ui, "small-caps", |ui| {
                    changed |= wide_text(ui, tr("Small caps (a=ᴀ)"), 1, &mut f.small_caps).1;
                    changed |= wide_text(ui, tr("Fractions (1/2=½)"), 1, &mut f.fractions).1;
                });
                changed |= wide_text(ui, tr("Contextual alternates (ABA=C)"), 1, &mut f.contextual).1;
                let number = s.editing_set.get_or_insert(1);
                field_pair(ui, "stylistic-set", |ui| {
                    field_cell(ui, "stylistic-set-number", |ui| {
                        captioned_number(ui, tr("Stylistic set"), number, 1..=20);
                    });
                    let mut rules = f.stylistic_sets.get(number).cloned().unwrap_or_default();
                    let mut edited = false;
                    // Each set has a field of its own, so text being typed is not carried to another set.
                    field_cell(ui, ("stylistic-set-rules", *number), |ui| {
                        edited |= wide_text(ui, tr("Replacements (A=B)"), 1, &mut rules).1;
                    });
                    if edited {
                        if rules.trim().is_empty() {
                            f.stylistic_sets.remove(number);
                        } else {
                            f.stylistic_sets.insert(*number, rules);
                        }
                        changed = true;
                    }
                });
                let mut tags =
                    vec![("smcp".to_owned(), tr("Preview small caps").to_owned()), ("frac".to_owned(), tr("Preview fractions").to_owned())];
                tags.push((format!("ss{number:02}"), tr("Preview this stylistic set").to_owned()));
                list_row(ui, "feature-previews", |ui| {
                    for (tag, label) in &tags {
                        let mut active = f.preview_features.contains(tag);
                        if captioned_check(ui, label, true, &mut active) {
                            if active {
                                f.preview_features.push(tag.clone());
                            } else {
                                f.preview_features.retain(|value| value != tag);
                            }
                            changed = true;
                        }
                    }
                });
            });
            changed |= variation_sequences_ui(ui, s, &st.doc, lang);
        });
        changed
    }

    /// The Info tab: the names and texts stored in the font. → whether one changed.
    fn info(&mut self, ui: &mut egui::Ui) -> bool {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let metadata = &mut self.s.features.metadata;
        let mut changed = false;
        section_from(ui, tr("Font metadata"), true, |ui| {
            let pairs = [
                [(tl_later!("Version (for example 1.025)"), 1, &mut metadata.version), (tl_later!("Trademark"), 1, &mut metadata.trademark)],
                [(tl_later!("Designer"), 1, &mut metadata.designer), (tl_later!("Designer website"), 1, &mut metadata.designer_url)],
                [(tl_later!("Manufacturer"), 1, &mut metadata.manufacturer), (tl_later!("Manufacturer website"), 1, &mut metadata.vendor_url)],
                [(tl_later!("Copyright"), 2, &mut metadata.copyright), (tl_later!("Description"), 2, &mut metadata.description)],
            ];
            for (row, mut pair) in pairs.into_iter().enumerate() {
                field_pair(ui, ("font-metadata", row), |ui| {
                    for (caption, lines, value) in &mut pair {
                        changed |= wide_text(ui, tr(caption), *lines, value).1;
                    }
                });
            }
            changed |= wide_text(ui, tr("License website"), 1, &mut metadata.license_url).1;
            changed |= wide_text(ui, tr("License text"), 2, &mut metadata.license).1;
        });
        changed |= localized_names::show(ui, self.s, lang);
        changed
    }

    /// The report of the last outline check and the last spacing proof, scrolled into view when they are new.
    fn results(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let s = &mut *self.s;
        let reveal = if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) { s.show_results.take() } else { None };
        ui.scope(|ui| {
            if let Some((_, audit)) = &s.audit {
                let shown = ui.scope(|ui| {
                    let jump = show_outline_audit(ui, audit, &mut s.audit_page, &mut s.audit_announce, lang);
                    self.asked.jump = self.asked.jump.or(jump);
                });
                if reveal == Some(Results::OutlineReport) {
                    // The report names the glyphs to fix, so it stays in view instead of the font's error. The notice or
                    // the warning of an export that ended since the check is newer and still scrolls into view.
                    if !audit_passed(audit) && s.show_message == Some(Message::Error) {
                        s.show_message = None;
                    }
                    s.body_scroll.start(ui, shown.response.rect, Some(egui::Align::Min));
                }
            }
            if let Some(rows) = &s.spacing {
                let shown = ui.scope(|ui| {
                    Notice::new(Tone::Good, tr("Spacing proof ready.")).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
                    show_spacing_table(ui, rows, lang);
                    if Button::new(tr("Save spacing CSV")).show(ui).clicked() {
                        self.asked.action = Some("csv");
                    }
                });
                if reveal == Some(Results::SpacingProof) {
                    s.body_scroll.start(ui, shown.response.rect, Some(egui::Align::Min));
                }
            }
        });
    }

    /// The part below the settings: what the last action did, the status of the installed font, and the buttons that
    /// export and install the font, with the other actions in a menu. Where the footer scrolls with the other parts
    /// (`scrolls`), a new status that the user asked for or has to act on scrolls into view, and stays in it when the line
    /// with the mapped characters returns above it with the preview.
    fn footer(&mut self, ui: &mut egui::Ui, scrolls: bool) {
        // The web build has no font store.
        #[cfg(not(target_arch = "wasm32"))]
        let new_status = painted(ui) && scrolls && self.s.show_message.take_if(|message| *message == Message::Installed).is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let moved_status = {
            let drawn = self.manual_preview || self.s.live.settled;
            if new_status {
                self.s.status_moves = !drawn;
            } else if !scrolls || self.s.show_message.is_some() {
                self.s.status_moves = false;
            }
            drawn && painted(ui) && std::mem::take(&mut self.s.status_moves)
        };
        self.messages(ui, scrolls);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(shown) = self.install.clone() {
            let lang = self.lang;
            let mut status = egui::Rect::NOTHING;
            if ui.available_width() < NARROW || shown.wants_a_line() {
                status = install::status(ui, &shown, lang);
                Row::new().fill_width().align(RowAlign::End).wrap(true).show(ui, |ui, _| self.buttons(ui, Some(&shown)));
            } else {
                Row::new().fill_width().show(ui, |ui, _| {
                    status = install::status(ui, &shown, lang);
                    self.buttons(ui, Some(&shown));
                });
            }
            if new_status || moved_status {
                self.scroll_to_message(status);
            }
            return;
        }
        Row::new().fill_width().align(RowAlign::End).wrap(true).show(ui, |ui, _| {
            #[cfg(not(target_arch = "wasm32"))]
            self.buttons(ui, None);
            #[cfg(target_arch = "wasm32")]
            {
                self.more(ui);
                self.export(ui, true);
            }
        });
    }

    /// The footer's buttons. While an install or a removal runs, only its Cancel shows.
    #[cfg(not(target_arch = "wasm32"))]
    fn buttons(&mut self, ui: &mut egui::Ui, shown: Option<&install::Shown>) {
        let mut more = None;
        if !shown.is_some_and(install::Shown::working) {
            more = Some(self.more(ui));
            self.export(ui, shown.is_none());
        }
        let Some(shown) = shown else { return };
        let settled = self.s.install.removal_settled(ui.input(|input| input.time), shown.offers_removal());
        let clicked = install::button(ui, shown, self.lang, settled);
        if let Some(asked) = clicked.asked {
            self.asked.install = Some((asked, crate::dialogs::missing_fonts::download::caller(ui)));
        }
        self.asked.jump = self.asked.jump.or(clicked.jump);
        if !painted(ui) {
            return;
        }
        let focused = ui.memory(|memory| memory.focused());
        if let Some(id) = self.s.install.next_focus(focused, more, clicked.button, shown.offers_removal()) {
            focus::request(ui.ctx(), FocusTarget::Id(id));
        }
    }

    /// The menu with the footer's other actions. → its button.
    fn more(&mut self, ui: &mut egui::Ui) -> egui::Id {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let label = tr("More font actions");
        let more = IconButton::new(IconId::new("more")).label(label).tooltip(label).popup(PopupKind::Menu).show(ui);
        Menu::new(label).opened_by(&more.response, Trigger::Click).show(ui, |ui, _| {
            let mut row = |ui: &mut egui::Ui, item: MenuItem<'_>, action: &'static str| {
                if item.show(ui).ran {
                    self.asked.action = Some(action);
                }
            };
            row(ui, MenuItem::new(tr("Save Settings")).enabled(!self.s.settings_saved()), "settings");
            let check = MenuItem::new(tr("Check")).tooltip(tr("Check every glyph's outlines and whether the font can be built."));
            row(ui, check, "check");
            row(ui, MenuItem::new(tr("Spacing proof")), "spacing");
            row(ui, MenuItem::new(tr("Save spacing CSV")).enabled(self.s.spacing.is_some()), "csv");
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(asked) = self.install.as_ref().and_then(|shown| install::menu(ui, shown, lang)) {
                self.asked.install = Some((asked, crate::dialogs::missing_fonts::download::caller(ui)));
            }
        });
        more.response.id
    }

    /// Export saves the format it names, and its menu saves another one, which it names from then on. It is the `leading`
    /// button where the font can't be installed, and has the look of the buttons beside it elsewhere.
    fn export(&mut self, ui: &mut egui::Ui, leading: bool) {
        let variant = if leading { Variant::PRIMARY } else { Variant::look(Emphasis::Filled, Tone::Neutral) };
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let format = self.s.export_format.unwrap_or(EXPORTS[0]);
        let short = if format == "web" { tr("web package").to_owned() } else { format.to_uppercase() };
        let entries = EXPORTS.map(|ext| Entry::new(ext, tr(export_name(ext))).checked(ext == format));
        let label = crate::i18n::fmt(tr("Export {format}"), &[("format", &short)]);
        let out = SplitButton::new(label, &entries).arrow_label(tr("Export format")).variant(variant).show(ui);
        if out.activated {
            self.asked.action = Some(format);
        }
        if let Some(picked) = out.chosen {
            self.s.export_format = Some(picked);
            self.asked.action = Some(picked);
        }
    }

    /// What the last check, export or suggestion did, and what went wrong. Where the messages scroll with the other
    /// parts (`scrolls`), a new error, size notice, suggestion or warning scrolls into view.
    fn messages(&mut self, ui: &mut egui::Ui, scrolls: bool) {
        let lang = self.lang;
        let tr = |text: &'static str| crate::i18n::tr(lang, text);
        let new = if painted(ui) && scrolls { self.s.show_message.take() } else { None };
        let s = &*self.s;
        let notice = |ui: &mut egui::Ui, tone: Tone, message: String| {
            Notice::new(tone, message).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui).response.rect
        };
        let mut shown = egui::Rect::NOTHING;
        let mut found = |message: Message, rect: egui::Rect| {
            if new == Some(message) {
                shown |= rect;
            }
        };
        if let Some(format) = s.checked_format {
            notice(ui, Tone::Good, format!("{format} {}", tr("export is ready.")));
        }
        if let Some(message) = s.specimen_sizes.as_deref().and_then(|sizes| specimen_size_notice(lang, sizes)) {
            found(Message::SpecimenSizes, notice(ui, Tone::Good, message));
        }
        if !s.mapped.is_empty() {
            // The characters have no space to wrap at.
            Text::new(s.mapped.clone()).elide(Elide::End).show(ui);
        }
        if let Some((added, missing, full)) = &s.suggestion {
            let status = if *full {
                tr("The list contains the maximum of 10,920 kerning pairs.")
            } else if *added {
                tr("The editor added kerning pairs.")
            } else {
                tr("The editor found no new kerning pairs.")
            };
            let message =
                if missing.is_empty() { status.to_string() } else { format!("{status} {} {missing}", tr("The editor skipped unmapped characters.")) };
            found(Message::Suggestion, notice(ui, Tone::Good, message));
        }
        if let Some(board) = self.active_board.filter(|board| Some(board.id) == s.opened_glyph) {
            notice(ui, Tone::Good, format!("{} {}", tr("Active glyph artboard"), board.name));
        }
        if !s.error.is_empty() {
            found(Message::Error, show_error(ui, lang, &s.error).rect);
        }
        if let Some(error) = &s.outline_error {
            found(Message::Error, show_error(ui, lang, error).rect);
        }
        if let Some(warnings) = self.st.and_then(|st| self.state.font_export_warnings.get(&st.uid)) {
            let warnings: Vec<_> = warnings.iter().map(|warning| crate::i18n::note(lang, warning)).collect();
            found(Message::Warnings, notice(ui, Tone::Warn, warnings.join(" ")));
        }
        if shown.is_positive() {
            self.scroll_to_message(shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use craft::ui::contract::Role;

    use super::super::tests::{choose_export, font_action, open_section, open_tab, settle_preview, studio_with_a_clean_glyph};
    use super::*;
    use crate::tests::panel_harness::Panel;

    fn dialog(panel: &Panel) -> egui::Rect {
        panel.rect_role("Create Font", Role::DIALOG)
    }

    /// Each tab shows its own settings, and the sample and the export row show on every one.
    #[test]
    fn each_tab_shows_its_settings_between_the_sample_and_the_export_row() {
        let mut panel = studio_with_a_clean_glyph();
        let own = [
            ("Glyphs", "Glyph coverage"),
            ("Spacing", "Font metrics"),
            ("Kerning", "Suggest Kerning"),
            ("Style", "Family style"),
            ("Features", "OpenType features"),
            ("Info", "Font metadata"),
        ];
        for (tab, control) in own {
            open_tab(&mut panel, tab);
            for (other, setting) in own {
                assert_eq!(panel.shows(setting), other == tab, "{setting} on the {tab} tab");
            }
            let (sample, setting, export) = (panel.rect("Sample"), panel.rect(control), panel.rect("Export TTF"));
            assert!(sample.bottom() <= setting.top() && setting.bottom() <= export.top(), "{tab}: {sample:?}, {setting:?}, {export:?}");
        }
    }

    /// The contrast of the painted `text` with the last opaque rectangle painted before it over its center. `shapes` come
    /// last painted first.
    fn text_contrast(shapes: &[egui::Shape], text: &str) -> f64 {
        let rgba = |color: egui::Color32| craft::theme::Rgba(color.to_srgba_unmultiplied());
        let (at, shape) = shapes
            .iter()
            .enumerate()
            .find_map(|(i, shape)| match shape {
                egui::Shape::Text(shape) if shape.galley.text() == text => Some((i, shape)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text} is painted"));
        let center = shape.visual_bounding_rect().center();
        let ground = shapes[at..].iter().find_map(|shape| match shape {
            egui::Shape::Rect(rect) if rect.rect.contains(center) && rect.fill.a() == 255 => Some(rect.fill),
            _ => None,
        });
        let ink = shape.override_text_color.unwrap_or_else(|| match shape.galley.job.sections.first().map(|section| section.format.color) {
            Some(color) if color != egui::Color32::PLACEHOLDER => color,
            _ => shape.fallback_color,
        });
        craft::theme::contrast_ratio(rgba(ink), rgba(ground.unwrap_or_else(|| panic!("{text} has a fill under it"))))
    }

    /// Captions, a field's value, a button and a section title read on the interface theme while the system is in the
    /// other mode.
    #[test]
    fn text_reads_on_the_interface_theme_in_the_other_system_mode() {
        let mut panel = studio_with_a_clean_glyph();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.features.glyph_metrics.insert('A', GlyphMetrics { advance: 617, left_bearing: 20 });
        }
        open_tab(&mut panel, "Spacing");
        open_section(&mut panel, "Glyph metrics");
        for (brightness, system) in [("light", egui::Theme::Dark), ("mediumDark", egui::Theme::Light)] {
            panel.app().session.prefs.ui_brightness = brightness.into();
            // The fixture reports no system mode, so egui takes this one for it.
            panel.ctx().options_mut(|options| options.fallback_theme = system);
            panel.advance(1.);
            panel.frame();
            let (shapes, _) = panel.paint_at(1.);
            for text in ["Baseline from top (1,000 units)", "Glyph metrics", "Advance A", "617", "Reset metrics A"] {
                let contrast = text_contrast(&shapes, text);
                assert!(contrast >= 4.5, "{brightness} on a {system:?} system: {text} at {contrast:.2}");
            }
        }
    }

    /// In a narrow window, the More tabs menu lists every tab by name, and picking one that does not fit opens it.
    #[test]
    fn the_more_tabs_menu_opens_a_tab_that_does_not_fit() {
        let mut panel = studio_with_a_clean_glyph();
        panel.exact_window(egui::vec2(320., 1600.)).frame();
        panel.frame();
        assert!(!panel.shows_role("Info", Role::TAB), "the Info tab does not fit");
        panel.click("More tabs");
        panel.frame();
        assert!(panel.shows_role("Glyphs", Role::MENU_ITEM_CHECK_BOX), "the menu marks the tab shown");
        for name in ["Spacing", "Kerning", "Style", "Features", "Info"] {
            assert!(panel.shows_role(name, Role::MENU_ITEM), "the menu lists {name}");
        }
        panel.click_role("Info", Role::MENU_ITEM);
        panel.advance(1.);
        panel.frame();
        assert!(panel.shows("Font metadata") && !panel.shows("Glyph coverage"), "the Info tab shows its settings");
    }

    /// The short fields of the Info tab stand in pairs that share the width of the long ones, and one under another in a
    /// narrow window.
    #[test]
    fn the_info_fields_stand_in_pairs_where_they_fit() {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Info");
        let fields = |panel: &Panel| ["Designer", "Designer website", "License website"].map(|name| panel.rect_role(name, Role::TEXT_INPUT));
        let [designer, website, license] = fields(&panel);
        assert!((designer.top() - website.top()).abs() < 1. && designer.right() < website.left(), "{designer:?} {website:?}");
        assert!((designer.left() - license.left()).abs() < 1. && (website.right() - license.right()).abs() < 1., "{license:?}");

        panel.exact_window(egui::vec2(320., 1600.)).frame();
        panel.advance(1.);
        panel.frame();
        let [designer, website, _] = fields(&panel);
        assert!(designer.bottom() < website.top() && (designer.left() - website.left()).abs() < 1., "{designer:?} {website:?}");
    }

    /// The short fields of the other tabs stand in pairs as those of the Info tab do, a select beside a text field included.
    #[test]
    fn the_fields_of_each_tab_stand_in_pairs_where_they_fit() {
        for (tab, section, [first, second]) in [
            (
                "Glyphs",
                "Glyph components and anchors",
                [("Base anchors (A=top:300:700)", Role::MULTILINE_TEXT_INPUT), ("Mark anchors (choose top or bottom)", Role::MULTILINE_TEXT_INPUT)],
            ),
            ("Spacing", "Linked glyph metrics", [("Target character", Role::TEXT_INPUT), ("Target metric", Role::COMBO_BOX)]),
            ("Kerning", "Apply kerning to groups", [("Left characters", Role::TEXT_INPUT), ("Right characters", Role::TEXT_INPUT)]),
            ("Style", "Optical size", [("Master weight", Role::SPIN_BUTTON), ("Master size (pt)", Role::SPIN_BUTTON)]),
            (
                "Features",
                "Unicode variation sequences",
                [("Variation base character (U+0041)", Role::TEXT_INPUT), ("Variation selector (U+FE00)", Role::TEXT_INPUT)],
            ),
        ] {
            let mut panel = studio_with_a_clean_glyph();
            open_tab(&mut panel, tab);
            open_section(&mut panel, section);
            let fields = |panel: &Panel| [first, second].map(|(name, role)| panel.rect_role(name, role));
            let [left, right] = fields(&panel);
            assert!((left.center().y - right.center().y).abs() < 1. && left.right() < right.left(), "{tab}: {left:?} {right:?}");
            assert!((left.width() - right.width()).abs() < 1., "{tab}: the two share the width: {left:?} {right:?}");

            panel.exact_window(egui::vec2(320., 1600.)).frame();
            panel.advance(1.);
            panel.frame();
            let [above, below] = fields(&panel);
            assert!(above.bottom() < below.top() && (above.left() - below.left()).abs() < 1., "{tab}: {above:?} {below:?}");
        }
    }

    /// A number field and the wider field of its pair both stay inside a narrow dialog, one under the other.
    #[test]
    fn a_number_and_the_field_of_its_pair_fit_in_a_narrow_dialog() {
        for (tab, section, first, second) in [
            ("Kerning", "Edit kerning pairs", ("Kerning pair", Role::COMBO_BOX), ("Kerning adjustment in font units", Role::SPIN_BUTTON)),
            (
                "Features",
                "Small caps, fractions and contextual alternates",
                ("Stylistic set", Role::SPIN_BUTTON),
                ("Replacements (A=B)", Role::TEXT_INPUT),
            ),
        ] {
            let mut panel = studio_with_a_clean_glyph();
            panel.app().ui.font_studio.as_mut().unwrap().pairs = "AA -30".into();
            panel.exact_window(egui::vec2(360., 2200.)).frame();
            open_tab(&mut panel, tab);
            open_section(&mut panel, section);
            panel.advance(1.);
            panel.frame();
            let edge = panel.rect("Sample").right();
            let [above, below] = [first, second].map(|(name, role)| panel.rect_role(name, role));
            assert!(above.bottom() < below.top(), "{tab}: {above:?} {below:?}");
            assert!(above.right().max(below.right()) < edge + 0.5, "{tab}: {above:?} {below:?}, the dialog ends at {edge}");
        }
    }

    /// Escape puts back the text of a field that a button applies, and keeps the text of a field that is applied as typed.
    #[test]
    fn escape_restores_only_the_text_that_a_button_applies() {
        let mut panel = studio_with_a_clean_glyph();
        for (section, name) in [("Assign glyph artboards", "Characters to assign"), ("Family and characters", "Characters")] {
            open_section(&mut panel, section);
            panel.click_at(panel.rect_role(name, Role::TEXT_INPUT).center());
            panel.type_text("QR");
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            panel.frame();
        }
        let app = panel.app();
        let studio = app.ui.font_studio.as_ref().unwrap();
        assert_eq!(studio.assign_characters, "");
        assert!(studio.sequence.contains("QR"), "{:?}", studio.sequence);
    }

    /// The sample field starts with one line and grows with its text to three.
    #[test]
    fn the_sample_field_grows_with_its_lines() {
        let mut panel = studio_with_a_clean_glyph();
        let mut height = |lines: usize| {
            panel.set_text("Sample", &["A"].repeat(lines).join("\n"));
            panel.frame();
            panel.rect("Sample").height()
        };
        let heights = [1, 2, SAMPLE_LINES, 2 * SAMPLE_LINES].map(&mut height);
        assert!(heights.is_sorted() && heights[0] < heights[1] && heights[1] < heights[2], "{heights:?}");
        assert!((heights[3] - heights[2]).abs() < 1., "a longer sample scrolls in the field: {heights:?}");
    }

    /// The tab stays when another drawing becomes active.
    #[test]
    fn the_tab_stays_when_the_drawing_changes() {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Info");
        panel.app().session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        panel.frame();
        panel.frame();
        assert!(panel.shows("Font metadata"));
    }

    /// The settings scroll under a sample and an export row that stay in place.
    #[test]
    fn the_sample_and_the_export_row_stay_while_the_settings_scroll() {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Info");
        panel.exact_window(egui::vec2(800., 700.)).frame();
        panel.advance(1.);
        panel.frame();
        let at = |panel: &Panel| (panel.rect("Sample"), panel.rect("Export TTF"), panel.rect("Designer").top());
        let (sample, export, setting) = at(&panel);
        assert!(dialog(&panel).contains_rect(sample) && dialog(&panel).contains_rect(export));
        panel.scroll_at(egui::pos2(sample.center().x, (panel.rect_role("Font metadata", Role::BUTTON).bottom() + export.top()) / 2.), -200.);
        panel.advance(1.);
        panel.frame();
        let (sample_after, export_after, setting_after) = at(&panel);
        assert!(setting_after < setting, "the settings scroll");
        assert_eq!((sample_after, export_after), (sample, export));
    }

    /// The header and the footer keep their places only where that leaves half of the window to the settings, or where
    /// everything fits.
    #[test]
    fn a_short_window_scrolls_all_parts_together() {
        let parts = Parts { header: 100., content: 400., footer: 40., ..Default::default() };
        assert!(Parts::default().scroll_together(1000., 0.), "nothing is measured before the first frame");
        assert!(!parts.scroll_together(600., 0.));
        assert!(!parts.scroll_together(300., 0.));
        assert!(parts.scroll_together(270., 0.));
        assert!(!Parts { content: 50., ..parts }.scroll_together(200., 0.), "everything fits");
    }

    /// Whether the window shows the whole line `text`.
    fn in_sight(panel: &Panel, text: &str) -> bool {
        panel.painted_runs(text).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(rect.shrink(0.5)))
    }

    /// A font dialog that fails where all parts scroll together scrolls its error into view, above the import below it.
    #[test]
    fn an_import_error_scrolls_into_view_in_a_short_window() {
        let mut panel = studio_with_a_clean_glyph();
        let picker = crate::tests::picks::scripted_browser(&mut panel.app());
        panel.exact_window(egui::vec2(800., 260.)).frame();
        let settle = |panel: &mut Panel| {
            for _ in 0..5 {
                panel.advance(1.);
                panel.frame();
            }
        };
        panel.focus_role("Glyph components and anchors", Role::BUTTON);
        settle(&mut panel);
        assert!(!in_sight(&panel, "Sample"), "the settings are below the sample");
        // The dialog fails while the import button still scrolls into view.
        panel.focus("Import Fonts…");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        picker.fail("Test font read failed.");
        file_asks::poll(&mut panel.app());
        settle(&mut panel);
        assert!(in_sight(&panel, "Test font read failed."));
    }

    /// Where all parts scroll together, the errors above the settings and the errors below them scroll into view on
    /// every tab, also from the other end of the window.
    #[test]
    fn a_new_error_scrolls_into_view_on_every_tab_of_a_short_window() {
        let mut panel = studio_with_a_clean_glyph();
        panel.exact_window(egui::vec2(800., 260.)).frame();
        let settle = |panel: &mut Panel| {
            for _ in 0..5 {
                panel.advance(1.);
                panel.frame();
            }
        };
        let (above, below) = ("Choose a font file of at most 32 MiB.", "Use an integer margin from 0 to 500.");
        for (tab, name) in TABS {
            panel.app().ui.font_studio_view.tab = tab;
            set_import_error(&mut panel.app(), Some(above.into()));
            settle(&mut panel);
            assert!(in_sight(&panel, above) && !in_sight(&panel, below), "{name}: the import error is in sight");
            {
                let mut app = panel.app();
                clear_panel_error(&mut app);
                let mut studio = app.ui.font_studio.take().unwrap();
                studio.margin = 501;
                studio.perform_action(&mut app, "check");
                studio.margin = 50;
                app.ui.font_studio = Some(studio);
            }
            settle(&mut panel);
            assert!(in_sight(&panel, below) && !in_sight(&panel, "Sample"), "{name}: the check's error is in sight");
        }
    }

    /// Runs Check with an outline report that names 26 glyphs to fix, and a font that does not build because of `error`.
    fn fail_the_check(panel: &Panel, error: &str) {
        let mut app = panel.app();
        let mut studio = app.ui.font_studio.take().unwrap();
        studio.perform_action(&mut app, "check");
        let (_, audit) = studio.audit.as_mut().unwrap();
        audit.issues = ('A'..='Z')
            .map(|character| vectorcraft_engine::font_export::OutlineIssue {
                character,
                index: 0,
                message: "The outline extends outside its artboard.".into(),
                detail: String::new(),
            })
            .collect();
        studio.fail(error.into());
        app.ui.font_studio = Some(studio);
    }

    /// Starts a scroll of the window.
    type StartScroll = fn(&mut Panel);

    /// Create Font with the letter A selected, in a window so short that all parts scroll together.
    fn short_window_on_a_letter() -> Panel {
        let mut panel = studio_with_a_clean_glyph();
        settle_preview(&mut panel);
        panel.click("Letter A");
        panel.exact_window(egui::vec2(800., 260.)).frame();
        panel
    }

    /// An error that appears in sight while the window still scrolls to a report, a letter or an earlier message stays in
    /// sight, also when the next frame is drawn after the end of the scroll's animation. Without a new error, the same
    /// scroll moves the error shown before out of sight.
    #[test]
    fn a_new_error_ends_the_scroll_in_progress() {
        const ABOVE: &str = "Choose a font file of at most 32 MiB.";
        let below = "Use an integer margin from 0 to 500.";
        let scrolls: [(&str, StartScroll); 3] = [
            ("the report", |panel| panel.app().ui.font_studio.as_mut().unwrap().show_results = Some(Results::OutlineReport)),
            ("a letter", |panel| panel.key(egui::Key::End, egui::Modifiers::NONE)),
            ("an earlier message", |panel| set_import_error(&mut panel.app(), Some(ABOVE.into()))),
        ];
        for (target, scroll) in scrolls {
            // The seconds from the last frame before the new error to the frame that shows it.
            for new_error in [None, Some(0.25), Some(20.)] {
                let mut panel = short_window_on_a_letter();
                // A scroll takes ten seconds, so that a few frames move the view by a few points only.
                panel.ctx().global_style_mut(|style| style.scroll_animation = egui::style::ScrollAnimation::duration(10.));
                let settle = |panel: &mut Panel| {
                    for _ in 0..5 {
                        panel.advance(10.);
                        panel.frame();
                    }
                };
                let fail = |panel: &Panel| panel.app().ui.font_studio.as_mut().unwrap().fail(below.into());
                set_import_error(&mut panel.app(), Some(ABOVE.into()));
                fail_the_check(&panel, below);
                settle(&mut panel);
                fail(&panel);
                settle(&mut panel);
                assert!(in_sight(&panel, below) && !in_sight(&panel, ABOVE), "{target}: the error below the settings is in sight");

                let before = panel.rect(below);
                scroll(&mut panel);
                panel.frame();
                for _ in 0..2 {
                    panel.advance(0.25);
                    panel.frame();
                }
                assert!(in_sight(&panel, below) && panel.rect(below).top() > before.top(), "{target}: the window starts to scroll to it");
                if let Some(seconds) = new_error {
                    fail(&panel);
                    panel.advance(seconds);
                    panel.frame();
                }
                settle(&mut panel);
                let shown = in_sight(&panel, below);
                assert_eq!(shown, new_error.is_some(), "{target}, {new_error:?}: a new error is in sight at the end, and an old one is not");
            }
        }
    }

    /// An error above the settings that appears in the frame that starts a scroll to a report or to a letter scrolls into
    /// view in place of that target.
    #[test]
    fn an_error_above_the_settings_takes_the_place_of_a_target_of_its_frame() {
        let error = "Choose a font file of at most 32 MiB.";
        let targets: [(&str, StartScroll); 2] = [
            ("the report", |panel| fail_the_check(panel, "Use an integer margin from 0 to 500.")),
            ("a letter", |panel| panel.key(egui::Key::End, egui::Modifiers::NONE)),
        ];
        for (target, scroll) in targets {
            for new_error in [false, true] {
                let mut panel = short_window_on_a_letter();
                let settle = |panel: &mut Panel| {
                    for _ in 0..5 {
                        panel.advance(1.);
                        panel.frame();
                    }
                };
                set_import_error(&mut panel.app(), Some(error.into()));
                settle(&mut panel);
                assert!(in_sight(&panel, error), "{target}: the window shows its start");
                if new_error {
                    set_import_error(&mut panel.app(), Some(error.into()));
                }
                scroll(&mut panel);
                settle(&mut panel);
                assert_eq!(in_sight(&panel, error), new_error, "{target}: a new error is in sight at the end, and an old one is not");
            }
        }
    }

    /// Where all parts scroll together, Check shows the start of an outline report that names glyphs to fix, also when
    /// the font does not build. The warning of an export that ends before the report is drawn scrolls into view instead.
    #[test]
    fn a_failed_check_shows_its_outline_report_in_a_short_window() {
        let mut panel = studio_with_a_clean_glyph();
        panel.exact_window(egui::vec2(800., 260.)).frame();
        let error = "Use an integer margin from 0 to 500.";
        let settle = |panel: &mut Panel| {
            for _ in 0..5 {
                panel.advance(1.);
                panel.frame();
            }
        };
        let report = "Glyphs with outline issues 26. Outline issues 26.";
        fail_the_check(&panel, error);
        settle(&mut panel);
        assert!(in_sight(&panel, report) && !in_sight(&panel, error));

        let warning = "UFOZ omits Windows ascent above 65,535 font units.";
        fail_the_check(&panel, error);
        let uid = panel.app().session.active().map(|st| st.uid);
        show_export_warnings(&mut panel.app(), uid, [warning]);
        settle(&mut panel);
        assert!(in_sight(&panel, warning) && !in_sight(&panel, report));
    }

    /// A new message that is already in sight leaves the view where the user scrolled it.
    #[test]
    fn a_message_in_sight_does_not_move_the_view() {
        let mut panel = studio_with_a_clean_glyph();
        panel.exact_window(egui::vec2(800., 260.)).frame();
        let error = "Use an integer margin from 0 to 500.";
        let fail = |panel: &mut Panel| {
            panel.app().ui.font_studio.as_mut().unwrap().fail(error.into());
            for _ in 0..5 {
                panel.advance(1.);
                panel.frame();
            }
        };
        fail(&mut panel);
        assert!(in_sight(&panel, error));
        let scrolled = panel.rect(error);
        panel.scroll_at(dialog(&panel).center(), 20.);
        for _ in 0..5 {
            panel.advance(1.);
            panel.frame();
        }
        let moved = panel.rect(error);
        assert!(in_sight(&panel, error) && moved.top() > scrolled.top(), "the error is lower in the view: {scrolled:?}, {moved:?}");
        fail(&mut panel);
        assert_eq!(panel.rect(error), moved);
    }

    /// A warning of an export that ends while another drawing is active scrolls into view once its drawing is back.
    #[test]
    fn an_export_warning_scrolls_into_view_when_its_drawing_is_back() {
        let mut panel = studio_with_a_clean_glyph();
        panel.exact_window(egui::vec2(800., 300.)).frame();
        let settle = |panel: &mut Panel| {
            for _ in 0..5 {
                panel.advance(1.);
                panel.frame();
            }
        };
        settle(&mut panel);
        assert!(in_sight(&panel, "Sample"), "the window shows its start");
        let warning = "UFOZ omits Windows ascent above 65,535 font units.";
        let uid = panel.app().session.active().map(|st| st.uid);
        panel.app().session.add_document(vectorcraft_doc::Document::new(300., 500.), None);
        settle(&mut panel);
        show_export_warnings(&mut panel.app(), uid, [warning]);
        settle(&mut panel);
        assert!(!in_sight(&panel, warning), "the other drawing does not show the warning");
        assert!(panel.app().session.set_active(0));
        settle(&mut panel);
        assert!(in_sight(&panel, warning));
    }

    /// An export error that makes the header too tall to stay in place scrolls into view, although all parts were
    /// scrolled to their end the last time they scrolled together. A resize alone brings that place back.
    #[test]
    fn an_export_error_shows_when_it_ends_the_fixed_header() {
        let mut panel = studio_with_a_clean_glyph();
        let picker = crate::tests::picks::scripted(&mut panel.app());
        let pinned = |panel: &Panel| panel.app().ui.font_studio.as_ref().unwrap().parts.pinned;
        let settle = |panel: &mut Panel| {
            for _ in 0..5 {
                panel.advance(1.);
                panel.frame();
            }
        };
        for section in ["Assign glyph artboards", "Glyph components and anchors"] {
            panel.click(section);
            settle(&mut panel);
        }
        let mut height = 700.;
        while pinned(&panel) {
            height -= 10.;
            assert!(height > 100., "a short window scrolls all parts together");
            panel.exact_window(egui::vec2(800., height)).frame();
            settle(&mut panel);
        }
        panel.scroll_at(dialog(&panel).center(), -5000.);
        settle(&mut panel);
        assert!(!in_sight(&panel, "Sample"));
        for (height, fixed) in [(height + 10., true), (height, false), (height + 10., true)] {
            panel.exact_window(egui::vec2(800., height)).frame();
            settle(&mut panel);
            assert_eq!((pinned(&panel), in_sight(&panel, "Sample")), (fixed, fixed), "at a height of {height}");
        }

        panel.click("Export TTF");
        picker.fail("Could not show the save dialog.");
        file_asks::poll(&mut panel.app());
        settle(&mut panel);
        assert!(!pinned(&panel), "the error leaves no room for a fixed header");
        assert!(in_sight(&panel, "TTF font export failed: Could not show the save dialog.") && in_sight(&panel, "Sample"));
    }

    /// Export saves TTF first, its menu saves another format, and the button names and saves that one from then on.
    #[test]
    fn export_names_and_saves_the_format_chosen_last() {
        let mut panel = studio_with_a_clean_glyph();
        let picker = crate::tests::picks::scripted(&mut panel.app());
        let asks = |panel: &mut Panel, count: usize, name: &str| {
            let requests = picker.requests();
            assert_eq!((requests.len(), requests.last().and_then(|request| request.file_name.as_deref())), (count, Some(name)));
            picker.cancel();
            file_asks::poll(&mut panel.app());
            panel.frame();
        };
        panel.click("Export TTF");
        asks(&mut panel, 1, "Proof-Regular.ttf");
        choose_export(&mut panel, "WOFF2 font");
        asks(&mut panel, 2, "Proof-Regular.woff2");
        assert!(!panel.shows("Export TTF"));
        panel.click("Export WOFF2");
        asks(&mut panel, 3, "Proof-Regular.woff2");
        panel.click("Export format");
        panel.frame();
        let current = |name: &str| panel.toggled(name) == Some(craft::behavior::Mixed::Same(true));
        assert!(current("WOFF2 font") && !current("TTF font"), "the menu marks the format that Export saves");
    }

    /// Save Settings has nothing to do until a setting or the sample changes, and the CSV needs a proof.
    #[test]
    fn the_menu_disables_what_has_nothing_to_do() {
        let mut panel = studio_with_a_clean_glyph();
        let enabled = |panel: &mut Panel, item: &str| {
            panel.click("More font actions");
            panel.frame();
            let enabled = panel.menu_item_enabled(item);
            panel.key(egui::Key::Escape, egui::Modifiers::NONE);
            panel.frame();
            enabled
        };
        assert!(enabled(&mut panel, "Save Settings"), "the drawing has no font settings yet");
        font_action(&mut panel, "Save Settings");
        assert!(!enabled(&mut panel, "Save Settings"));
        for change in [|studio: &mut Studio| studio.sample = "AA".into(), |studio: &mut Studio| studio.margin = 60] {
            if let Some(studio) = panel.app().ui.font_studio.as_mut() {
                change(studio);
                studio.settings_changed();
            }
            panel.frame();
            assert!(enabled(&mut panel, "Save Settings"));
            font_action(&mut panel, "Save Settings");
            assert!(!enabled(&mut panel, "Save Settings"));
        }

        assert!(!enabled(&mut panel, "Save spacing CSV"));
        font_action(&mut panel, "Spacing proof");
        assert!(enabled(&mut panel, "Save spacing CSV"));
    }

    /// Check reports the outlines and whether the font builds, with one button.
    #[test]
    fn check_reports_the_outlines_and_the_font() {
        let mut panel = studio_with_a_clean_glyph();
        font_action(&mut panel, "Check");
        assert!(panel.shows("No outline issues found."));
        assert!(panel.shows("TTF export is ready."));
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.family.clear();
            studio.settings_changed();
        }
        font_action(&mut panel, "Check");
        assert!(panel.shows("No outline issues found."), "the outline report stays beside the font's error");
        assert!(!panel.shows("TTF export is ready."));
        assert!(panel.app().ui.font_studio.as_ref().is_some_and(|studio| !studio.error.is_empty()));
    }

    /// Check shows distinct errors from both checks.
    #[test]
    fn check_shows_both_errors() {
        let mut panel = studio_with_a_clean_glyph();
        {
            let mut app = panel.app();
            let mut studio = app.ui.font_studio.take().unwrap();
            // The audit checks the baseline first, while export checks the margin first.
            studio.baseline = Some(1001);
            studio.margin = 501;
            studio.perform_action(&mut app, "check");
            studio.baseline = None;
            studio.margin = 50;
            app.ui.font_studio = Some(studio);
        }
        panel.frame();
        let font = "Use an integer margin from 0 to 500.";
        let outline = "Use an integer baseline from 0 to 1,000.";
        assert!(panel.shows(font));
        assert!(panel.shows(outline));
        assert!(panel.rect(font).top() < panel.rect(outline).top());
    }

    /// A new spacing proof scrolls into view below a long outline report.
    #[test]
    fn a_spacing_proof_scrolls_into_view_below_the_outline_report() {
        let mut panel = studio_with_a_clean_glyph();
        open_tab(&mut panel, "Spacing");
        settle_preview(&mut panel);
        panel.ctx().global_style_mut(|style| {
            style.animation_time = 0.;
            style.scroll_animation = egui::style::ScrollAnimation::none();
        });
        // The window leaves more than half of its height to the settings, so the export row stays in place below them.
        panel.exact_window(egui::vec2(1200., 1000.)).frame();
        panel.frame();
        font_action(&mut panel, "Check");
        // Supply a long report while keeping the glyph usable for the spacing proof.
        {
            let mut app = panel.app();
            let (_, audit) = app.ui.font_studio.as_mut().unwrap().audit.as_mut().unwrap();
            audit.issues = ('A'..='Z')
                .map(|character| vectorcraft_engine::font_export::OutlineIssue {
                    character,
                    index: 0,
                    message: "The outline extends outside its artboard.".into(),
                    detail: String::new(),
                })
                .collect();
        }
        panel.frame();
        panel.frame();
        // A label starts on a whole pixel, which can be up to half a pixel outside a dialog centered between two pixels.
        let visible = |panel: &Panel, text| {
            let half_pixel = 0.5 / panel.ctx().pixels_per_point();
            panel.painted_runs(text).iter().any(|(rect, clip, elided)| !elided && clip.contains_rect(rect.shrink(half_pixel)))
        };
        let report = "Glyphs with outline issues 26. Outline issues 26.";
        let tab = panel.rect_role("Spacing", Role::TAB);
        let button = panel.rect("More font actions");
        assert!(dialog(&panel).contains_rect(button));
        let at = egui::pos2(dialog(&panel).center().x, (tab.bottom() + button.top()) / 2.);
        if !visible(&panel, report) {
            panel.scroll_at(at, at.y - panel.rect(report).center().y);
            panel.end_wheel();
            panel.frame();
        }
        assert!(visible(&panel, report));
        let last = panel.rect("Z  U+005A Go to glyph artboard");
        assert!(last.top() > button.bottom(), "the report is longer than the settings' view, so the proof starts out of sight");
        font_action(&mut panel, "Spacing proof");
        panel.advance(1.);
        panel.frame();
        panel.frame();
        assert!(visible(&panel, "Spacing proof ready."), "the new proof is inside the settings' view");
    }

    /// The characters of a font have no space to wrap at. They end short of the window's edge, and Export stays in it.
    #[test]
    fn a_long_run_of_characters_leaves_the_export_button_in_the_window() {
        let mut panel = studio_with_a_clean_glyph();
        settle_preview(&mut panel);
        let characters: String = ('0'..='~').collect();
        if let Some(studio) = panel.app().ui.font_studio.as_mut() {
            studio.mapped = characters.clone();
        }
        panel.frame();
        panel.frame();
        assert!(panel.shows(&characters));
        assert!(dialog(&panel).contains_rect(panel.rect("Export TTF")));
    }

    /// Each state that keeps characters from being assigned has its own reason.
    #[test]
    fn a_dimmed_assign_button_has_a_reason() {
        let lang = crate::i18n::Lang::EN;
        let studio =
            |sequence: &str, characters: &str| Studio { sequence: sequence.into(), assign_characters: characters.into(), ..Default::default() };
        let reason = |studio: &Studio, saved, picked| assign_refusal(lang, studio, saved, picked).unwrap_or_default();
        assert!(reason(&studio("AB", "X"), "", 1).starts_with("Clear or save the character sequence"));
        let mut mapped = studio("AB", "X");
        assert!(reason(&mapped, "AB", 1).starts_with("Convert the saved character sequence"));
        mapped.assign_use_names = true;
        assert_eq!(assign_refusal(lang, &mapped, "AB", 1), None);
        assert_eq!(reason(&studio("", "X"), "", 0), "Select artboards with the Artboard tool.");
        assert_eq!(reason(&studio("", "XY"), "", 1), "Selected artboards: 1. Characters entered: 2.");
        let mut unread = studio("", "X");
        unread.unread = Some("Unreadable settings".into());
        assert_eq!(reason(&unread, "", 1), "Save the settings before you assign characters.");
    }

    /// Selecting art shows the Contextual Task Bar below Create Font in the window order, though the bar opens later.
    #[test]
    fn the_task_bar_appears_below_create_font() {
        use craft_geom::shapes;
        use vectorcraft_doc::{Appearance, Document, Node};

        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut doc = Document::new(300., 500.);
        let layer = doc.layers[0].id;
        let art = doc.alloc_id();
        let node = Node::path(art, shapes::rectangle(craft_geom::Rect::new(40., 60., 200., 300.)), Appearance::default_art());
        doc.insert(Some(layer), 0, node).unwrap();
        let mut session = vectorcraft_engine::Session::new();
        session.add_document(doc, None);
        let mut app = VectorcraftApp::new(session, Default::default());
        app.select_tool("selection");
        let mut window = Panel::new(app, |app, ui| app.ui(ui));
        window.room(egui::vec2(1400., 900.)).frame();
        // The bar for the empty canvas gives way while it is off, so the selection's bar appears anew.
        window.app().ui.task_bar = false;
        window.app().ui.font_studio = Some(Studio { open: true, ..Default::default() });
        window.frame();
        window.frame();
        let create_font = window.ctx().layer_id_at(dialog(&window).center()).unwrap();
        window.app().run("select.set", serde_json::json!({"ids": [art.0]})).unwrap();
        window.app().ui.task_bar = true;
        window.frame();
        window.frame();
        window.frame();
        assert!(window.shows(crate::tests::taskbar::BAR), "the selection shows the bar");
        let top = window.ctx().memory(|memory| memory.areas().top_layer_id(create_font.order));
        assert_eq!(top, Some(create_font));
    }
}
