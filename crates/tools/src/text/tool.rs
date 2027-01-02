use super::plain::{char_range_to_bytes, surrounding_byte_ranges};
use super::ports::{ported, ports, ports_shown};
use super::{
    Action, BezPath, Cursor, DrawingSelection, HoverTarget, LoadedText, Mode, Mods, NodeId, Overlay, Point, PointerEvent, PointerKind, Preedit,
    Range, Rect, Shape, SurroundingUnit, TextKind, TextRun, Tool, ToolContext, ToolKey, TypeFragment, TypeStyles, TypeTool, Value, double_click_port,
    edit, json,
};
use vectorcraft_text::PositionedGlyph;

/// The `copy` option's copied type: a list of text runs, or a [`TypeFragment`], with
/// `clipboard` beside its keys when `text.paste` is to paste it ([`from_clipboard`]).
fn copy_option(v: &Value) -> Option<TypeFragment> {
    let answers = |c: &Value| c.as_object().is_some_and(|o| o.iter().all(|(k, a)| paste_answer(k, a)));
    if v.get("clipboard").is_some_and(|c| !c.is_boolean() && !answers(c)) {
        return None;
    }
    if v.is_array() {
        let runs: Vec<TextRun> = serde_json::from_value(v.clone()).ok()?;
        return Some(TypeFragment { runs, ..Default::default() });
    }
    serde_json::from_value(v.clone()).ok()
}

/// Whether `text.paste` takes `value` as its answer `key`: one choice for everything the question is
/// about, or an object with a choice for each swatch or color model; null is no answer.
fn paste_answer(key: &str, value: &Value) -> bool {
    let one = |v: &Value| match key {
        "swatchConflict" => matches!(v.as_str(), Some("merge" | "add")),
        "profileMismatch" => matches!(v.as_str(), Some("preserveNumbers" | "convert")),
        _ => false,
    };
    match value {
        Value::Null => matches!(key, "swatchConflict" | "profileMismatch"),
        Value::Object(each) => match key {
            "swatchConflict" => each.values().all(one),
            "profileMismatch" => each.iter().all(|(model, v)| matches!(model.as_str(), "rgb" | "cmyk") && one(v)),
            _ => false,
        },
        v => one(v),
    }
}

/// The `clipboard` key of a `copy` option as [`TypeTool::from_clipboard`] keeps it: `true`, or the
/// answers `{swatchConflict?, profileMismatch?}` that `text.paste` takes.
fn from_clipboard(v: &Value) -> Option<serde_json::Map<String, Value>> {
    match v.get("clipboard")? {
        Value::Bool(true) => Some(serde_json::Map::new()),
        Value::Object(answers) => Some(answers.clone()),
        _ => None,
    }
}

/// End stays on a visible line, even if a soft return's continuation has no line.
fn visible_line_end(lay: &vectorcraft_text::TextLayout, kind: &TextKind, text: &str, caret: usize) -> usize {
    let to = vectorcraft_text::line_end_of(lay, caret);
    if caret < to
        && matches!(kind, TextKind::Area { .. })
        && lay.overflow
        && lay.line_of(caret) + 1 == lay.lines.len()
        && lay.lines.last().is_some_and(|line| line.start < line.end && to == line.end)
        && let Some(before) = text.get(..to).and_then(|s| s.strip_suffix('\u{2028}'))
    {
        return before.len();
    }
    to
}

/// Down past the last laid-out line stays at its visible end, like End.
fn visible_vertical_caret(lay: &vectorcraft_text::TextLayout, kind: &TextKind, text: &str, caret: usize, delta: i32, goal_x: f64) -> usize {
    if delta > 0 && lay.line_of(caret) + 1 == lay.lines.len() {
        visible_line_end(lay, kind, text, caret)
    } else {
        vectorcraft_text::caret_vertical(lay, caret, delta, goal_x)
    }
}

/// Whether the Left and Right arrows take the carets of `text` in the order in which they are drawn, and not in the
/// order of the text: in type with right-to-left letters, and in type on a path where a caret can be drawn before
/// an earlier one. There, a negative advance draws one so, and so does a ligature that Spacing or negative
/// kerning closes up, as its inner carets then stand past its end or past the next letter. Type on a path
/// that has a character without a glyph, such as a paragraph break or type that overflows, goes by the text: the
/// caret of such a character has no place of its own on the path.
fn in_drawn_order(lay: &vectorcraft_text::TextLayout, text: &str) -> bool {
    if lay.glyphs.iter().any(|g| g.rtl) {
        return true;
    }
    let inner_can_turn = |g: &PositionedGlyph, at: f64| g.path_at.is_some() || !(0.0..=g.advance).contains(&(g.width_start + at * g.width));
    let can_turn = |g: &PositionedGlyph| g.advance < 0.0 || g.carets.iter().any(|&(_, at)| inner_can_turn(g, at));
    if !lay.on_path || !lay.glyphs.iter().any(can_turn) {
        return false;
    }
    let mut letters = lay.glyphs.iter().filter(|g| g.len > 0);
    let drawn_to = letters.try_fold(0, |end: usize, g| (g.byte <= end).then_some(end.max(g.byte + g.len)));
    drawn_to == Some(text.len())
}

/// Where the Left arrow, or the Right one (`right`), takes the caret from `caret`: over one whole cluster.
fn beside(lay: &vectorcraft_text::TextLayout, text: &str, caret: usize, right: bool) -> usize {
    if in_drawn_order(lay, text) {
        vectorcraft_text::caret_horizontal_cluster(lay, text, caret, right)
    } else if right {
        edit::next_cluster(text, caret)
    } else {
        edit::prev_cluster(text, caret)
    }
}

/// The end of the selection of `text` from `a` to `b` that the Left arrow, or the Right one (`right`), leaves the
/// caret at.
fn selection_end(lay: &vectorcraft_text::TextLayout, text: &str, a: usize, b: usize, right: bool) -> usize {
    let turned = in_drawn_order(lay, text) && vectorcraft_text::caret_right_of(lay, a, b);
    if turned == right { a } else { b }
}

impl Tool for TypeTool {
    fn id(&self) -> &'static str {
        match (self.mode, self.vertical) {
            (Mode::Type, false) => "type",
            (Mode::Type, true) => "verticalType",
            (Mode::Area, false) => "areaType",
            (Mode::Area, true) => "verticalAreaType",
            (Mode::OnPath, false) => "typeOnPath",
            (Mode::OnPath, true) => "verticalTypeOnPath",
        }
    }
    fn busy(&self) -> bool {
        self.press.is_some() || self.selecting || self.loaded.is_some()
    }
    fn holds_loaded_text(&self) -> bool {
        self.press.is_none() && !self.selecting && self.loaded.is_some_and(|text| !text.pressed())
    }
    fn hover_ended(&mut self, _cx: &ToolContext) {
        if !self.busy() {
            self.snap.clear();
        }
    }
    fn edits_on_release(&self) -> bool {
        self.press.is_some() || self.loaded.is_some_and(LoadedText::pressed)
    }
    fn wants_text(&self) -> bool {
        self.editing.is_some()
    }
    /// Escape while editing is the tool's: it goes back to the tool whose double-click on type
    /// chose this tool, or to the Selection tool when none did (#1686). With the pointer loaded
    /// with text, Escape drops the text.
    fn claims_key(&self, _: &ToolContext, key: ToolKey) -> bool {
        key == ToolKey::Escape && (self.editing.is_some() || self.loaded.is_some())
    }
    /// If the original text still exists, a dropped press restores its edit target, caret, and anchor,
    /// and the whole story when Select All had selected it. It loads no text from a port, and text
    /// loaded before it stays loaded.
    fn drop_press(&mut self, cx: &ToolContext) -> Vec<Action> {
        let mut out = vec![];
        if let Some(before) = self.before_press.take() {
            if self.editing != before.editing {
                out.extend(self.finish(cx));
                if let Some(id) = before.editing.filter(|id| Self::text(cx, *id).is_some()) {
                    self.start_editing(id, before.caret);
                    self.remember(cx);
                }
            }
            self.fresh = before.fresh.filter(|id| self.editing == Some(*id));
            self.before_new = before.before_new.filter(|_| self.editing == before.editing);
            (self.caret, self.anchor) = (before.caret, before.anchor);
            self.story = if self.editing == before.editing { before.story } else { vec![] };
            self.loaded = before.loaded;
        }
        self.selecting = false;
        self.clicks = (None, 0);
        self.press = None;
        self.held = None;
        self.drag = None;
        self.snap.clear();
        out
    }
    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down => {
                let before = super::BeforePress {
                    editing: self.editing,
                    fresh: self.fresh,
                    before_new: self.before_new.clone(),
                    caret: self.caret,
                    anchor: self.anchor,
                    story: self.story.clone(),
                    loaded: self.loaded.map(LoadedText::unpressed),
                };
                let edit = std::mem::take(&mut self.edit_at_press);
                if let Some(text) = self.loaded {
                    let (text, out) = text.pointer(cx, ev);
                    self.loaded = text;
                    if let Some(out) = out {
                        self.before_press = Some(before);
                        return out;
                    }
                }
                if !edit && let Some(out) = self.load_at(cx, ev.pos) {
                    self.before_press = Some(before);
                    return out;
                }
                if let Some(byte) = self.hit_edited(cx, ev.pos) {
                    let same = self.clicks.0.is_some_and(|q| (q - ev.pos).hypot() <= cx.tol(4.0));
                    let n = if same { self.clicks.1 + 1 } else { 1 };
                    self.clicks = (Some(ev.pos), n);
                    self.before_press = Some(before);
                    let out = self.move_to(byte, ev.mods.shift);
                    self.goal_x = None;
                    if n >= 3 {
                        self.select_word_or_para(cx, true);
                        self.clicks.1 = 0;
                    } else {
                        self.selecting = true;
                    }
                    return out;
                }
                self.clicks = (None, 0);
                // A press on other type edits it from there, so a drag selects its text at once,
                // as it does in the type being edited. While the question about its fonts is open,
                // the press does nothing more, and the edit in progress goes on.
                if let Some(out) = self.edit_at(cx, ev.pos) {
                    if self.pending_edit.is_some() {
                        return out;
                    }
                    self.selecting = true;
                    self.before_press = Some(before);
                    return out;
                }
                self.press = Some((ev.pos, self.snap.press(cx, ev.pos, self.editing.as_slice(), None)));
                self.held = Some(self.acting(ev.mods));
                self.drag = None;
                vec![]
            }
            PointerKind::Drag => {
                let out = self.select_from_port(cx, ev.pos).unwrap_or_default();
                if let Some(out) = self.move_loaded(cx, ev) {
                    return out;
                }
                if self.selecting {
                    if let Some(id) = self.editing
                        && let Some(t) = self.current(cx)
                        && let Some(local) = Self::layout_point(cx, id, &t, ev.pos)
                    {
                        let lay = self.layout(&t);
                        self.caret = vectorcraft_text::hit_byte_of(&t, &lay, local);
                        self.clicks = (None, 0);
                    }
                } else if self.press.is_some() {
                    self.drag = Some(self.snap.drag(cx, ev.pos, None));
                }
                out
            }
            PointerKind::Up => {
                self.before_press = None;
                if let Some(out) = self.move_loaded(cx, ev) {
                    return out;
                }
                if self.selecting {
                    self.selecting = false;
                    return vec![];
                }
                self.snap.clear();
                let Some((start, at)) = self.press.take() else { return vec![] };
                self.on_up(cx, start, at)
            }
            PointerKind::DoubleClick => {
                if let Some(out) = self.select_over_port(cx, ev.pos, false) {
                    return out;
                }
                // The first press on the port loaded the text and the second put it down.
                if self.loaded.is_none()
                    && self.editing.is_none()
                    && self.port_text(cx, ev.pos).is_some()
                    && let Some(out) = double_click_port(cx, ev.pos)
                {
                    return out;
                }
                if self.editing.is_some() && self.hit_edited(cx, ev.pos).is_some() {
                    self.select_word_or_para(cx, false);
                    self.clicks = (Some(ev.pos), 2);
                }
                vec![]
            }
            PointerKind::TripleClick => self.select_over_port(cx, ev.pos, true).unwrap_or_default(),
            PointerKind::Move => {
                if self.loaded.is_some() || self.port_text(cx, ev.pos).is_some() {
                    // A press here makes no new type to snap.
                    self.snap.clear();
                } else {
                    // The type being edited is no target: its guides would only point at itself.
                    self.snap.hover(cx, ev.pos, self.editing.as_slice(), None);
                    // Nor does a press in type make any. Only guides need the hit test.
                    if !self.snap.guides().is_empty() && self.puts_caret(cx, ev.pos) {
                        self.snap.clear();
                    }
                }
                vec![]
            }
        }
    }
    fn text_input(&mut self, cx: &ToolContext, s: &str) -> Vec<Action> {
        let insert_font = self.insert_font.take();
        let ime_commit_style = self.ime_commit_style.take();
        if self.editing.is_none() {
            return vec![];
        }
        // An IME commit replaces its marked text (an empty commit just removes it).
        let committing = self.preedit.is_some();
        // A space typed on its own at a caret may start a list.
        let list_space = !committing && s == " " && self.caret == self.anchor;
        if committing && s.is_empty() {
            return self.ime_preedit(cx, "", None);
        }
        if let Some(p) = self.preedit.take() {
            self.anchor = p.range.start;
            self.caret = p.range.end;
            if let Some(style) = ime_commit_style {
                self.clicks = (None, 0);
                return self.replace(cx, "", Some(TypeFragment { runs: vec![TextRun::new(s, style)], ..Default::default() }));
            }
        }
        let Some(s) = self.input_text(cx, s) else { return vec![] };
        self.clicks = (None, 0);
        if let Some((family, style)) = insert_font
            && let Some(t) = self.current(cx)
        {
            let (start, end) = self.sel();
            // The look that plain text typed here takes; `replace` keeps a fragment's look as it is.
            let own = edit::typed_style(&t, start, end, || TypeStyles::of(cx.doc));
            let style = edit::with_insert_font(own, family, style);
            return self.replace(cx, "", Some(TypeFragment { runs: vec![TextRun::new(s, style)], ..Default::default() }));
        }
        // Pasting what we copied keeps its formatting (unless pasted text is kept plain). The same
        // text typed on the keyboard is no paste.
        if !committing && !cx.typed_from_keyboard && !s.is_empty() && s == self.clipboard.text() && !cx.paste_plain_text {
            if self.from_clipboard.is_some() {
                return self.paste_with_resources(cx);
            }
            let copied = self.copied_type(cx);
            return self.replace(cx, "", Some(copied));
        }
        // A letter may make the closing quote before it an apostrophe.
        let quote = self.apostrophe_before(cx, &s);
        let mut out = self.replace_after(cx, quote, &s, None);
        if list_space {
            out.extend(self.start_typed_list(cx));
        }
        out
    }
    fn text_as_inserted(&self, cx: &ToolContext, s: &str) -> Option<String> {
        self.editing?;
        self.input_text(cx, s)
    }
    /// Handle an editing key: ignore keys while an IME composes, remap arrows in vertical text, step
    /// type attributes with Alt, and otherwise edit, navigate or end the session.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        // The IME owns the keys while it composes (the UI doesn't send them; this is a guard).
        if self.preedit.is_some() {
            return vec![];
        }
        if key == ToolKey::Escape && self.cancel_press() {
            return vec![];
        }
        let Some(t) = self.current(cx) else {
            self.edit_none();
            return vec![];
        };
        let text = t.plain_text();
        let len = text.len();
        let story = self.story_selected(cx);
        let selected = (self.caret, self.anchor);
        self.caret = self.caret.min(len);
        self.anchor = self.anchor.min(len);
        let (a, b) = self.sel();
        // Alt+arrows step the type by the Preferences › Type increments (Cmd/Ctrl too: five steps).
        if let Some(out) = self.step_attribute(cx, key, mods, a, b, t.vertical) {
            self.keep_story_offsets(story, selected);
            return out;
        }
        let word = mods.cmd || mods.alt;
        let lay = self.layout(&t);
        let key = if lay.vertical {
            match key {
                ToolKey::Up => ToolKey::Left,
                ToolKey::Down => ToolKey::Right,
                ToolKey::Right => ToolKey::Up,
                ToolKey::Left => ToolKey::Down,
                other => other,
            }
        } else {
            key
        };
        let vertical = matches!(key, ToolKey::Up | ToolKey::Down);
        if !vertical {
            self.goal_x = None;
        }
        match key {
            // Escape ends editing and goes back to the tool used before double-clicking into type
            // (or to the Selection tool by default), the type selected: the keyboard is free for
            // tool shortcuts again (#1686).
            ToolKey::Escape => self.end_editing(cx),
            ToolKey::Enter => self.enter(cx, mods),
            ToolKey::Tab if story => self.replace(cx, "\t", None),
            ToolKey::Tab => self.tab(cx, &t, &text, (a, b), mods.shift),
            ToolKey::Backspace | ToolKey::Delete if a != b || story => self.replace(cx, "", None),
            ToolKey::Backspace if self.caret > 0 => {
                self.anchor = if word { edit::prev_word(&text, self.caret) } else { edit::prev_char(&text, self.caret) };
                self.replace(cx, "", None)
            }
            // Backspace takes back one character (a mistyped Thai tone mark, say); Delete, the
            // Left and Right arrows a whole cluster.
            ToolKey::Delete if self.caret < len => {
                self.anchor = if word { edit::next_word(&text, self.caret) } else { edit::next_cluster(&text, self.caret) };
                self.replace(cx, "", None)
            }
            ToolKey::Left => {
                let to = if a != b && !mods.shift {
                    selection_end(&lay, &text, a, b, false)
                } else if word {
                    edit::prev_word(&text, self.caret)
                } else {
                    beside(&lay, &text, self.caret, false)
                };
                self.move_to(to, mods.shift)
            }
            ToolKey::Right => {
                let to = if a != b && !mods.shift {
                    selection_end(&lay, &text, a, b, true)
                } else if word {
                    edit::next_word(&text, self.caret)
                } else {
                    beside(&lay, &text, self.caret, true)
                };
                self.move_to(to, mods.shift)
            }
            ToolKey::Up | ToolKey::Down => {
                let d = if key == ToolKey::Up { -1 } else { 1 };
                let from = if a != b && !mods.shift { if d < 0 { a } else { b } } else { self.caret };
                let x = self.goal_x.unwrap_or_else(|| lay.logical_point(vectorcraft_text::caret_position(&lay, from).0).x);
                let to = if mods.cmd {
                    // Cmd+Up/Down: paragraph start / end.
                    let p = edit::paragraph_at(&text, from);
                    if d < 0 {
                        if from == p.start { edit::paragraph_at(&text, p.start.saturating_sub(1)).start } else { p.start }
                    } else if from == p.end {
                        edit::paragraph_at(&text, (p.end + 1).min(len)).end
                    } else {
                        p.end
                    }
                } else {
                    visible_vertical_caret(&lay, &t.kind, &text, from, d, x)
                };
                let out = self.move_to(to, mods.shift);
                self.goal_x = Some(x);
                out
            }
            ToolKey::Home => {
                let to = if mods.cmd { 0 } else { vectorcraft_text::line_home(&lay, self.caret) };
                self.move_to(to, mods.shift)
            }
            ToolKey::End => {
                let to = if mods.cmd { len } else { visible_line_end(&lay, &t.kind, &text, self.caret) };
                self.move_to(to, mods.shift)
            }
            _ => {
                self.keep_story_offsets(story, selected);
                vec![]
            }
        }
    }
    fn ime_preedit(&mut self, cx: &ToolContext, text: &str, active_chars: Option<Range<usize>>) -> Vec<Action> {
        if self.editing.is_none() {
            return vec![];
        }
        // A clear with nothing marked (some integrations send one when the IME is enabled) must
        // not delete the selection.
        if text.is_empty() && self.preedit.is_none() {
            return vec![];
        }
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        // The new marked text replaces the previous one, or the selection when it starts.
        if let Some(p) = self.preedit.take() {
            self.anchor = p.range.start;
            self.caret = p.range.end;
        }
        self.clicks = (None, 0);
        let mut out = self.replace(cx, &text, None);
        if text.is_empty() {
            // An empty composition must keep earlier text, formatting, and story edits.
            if self
                .typing
                .as_ref()
                .is_some_and(|ty| ty.cur == ty.base && ty.paras == ty.base_paras && ty.ruby == ty.base_ruby && !ty.pasted && ty.clear.is_empty())
            {
                self.typing = None;
                out.push(Action::Cancel);
            }
            return out;
        }
        let end = self.caret;
        let start = end.saturating_sub(text.len());
        self.preedit = Some(Preedit { range: start..end, active: active_chars.and_then(|r| char_range_to_bytes(&text, r)) });
        out
    }
    /// Delete the requested bytes or characters before and after the selection or marked text,
    /// preserving the selection direction and composition and refusing a stale session; byte counts
    /// round inward to UTF-8 boundaries.
    fn ime_delete_surrounding(&mut self, cx: &ToolContext, before: usize, after: usize, unit: SurroundingUnit) -> Vec<Action> {
        let Some(id) = self.editing else { return vec![] };
        // The document changed under the session (undo, a panel edit): the ranges below would index
        // text that is no longer there. The commit that follows resets the session; do not delete
        // from the wrong text in the meantime.
        if let Some(t) = Self::text(cx, id)
            && !cx.deferred_text_preview
            && self.typing.as_ref().is_some_and(|ty| ty.cur != t.runs)
        {
            return vec![];
        }
        // Walk the runs in place: joining the whole edited text here would copy a large document
        // for every IME deletion event, though only the characters next to the selection matter.
        let Some(segments) = self.plain_segments(cx) else { return vec![] };
        let protected = match &self.preedit {
            Some(p) => p.range.clone(),
            None => {
                let (start, end) = self.sel();
                start..end
            }
        };
        let ranges: Vec<_> =
            surrounding_byte_ranges(&segments, protected, before, after, unit).into_iter().filter(|(start, end)| start < end).collect();
        if ranges.is_empty() {
            return vec![];
        }
        self.delete_ranges(cx, &ranges)
    }
    /// Return the active Type tool's stable IME owner (document uid, target id, replacement epoch),
    /// or `None` when nothing is being edited.
    fn ime_target(&self, cx: &ToolContext) -> Option<(u64, u64, u64)> {
        let id = self.editing?;
        Self::text(cx, id)?;
        Some((cx.revision.0, id.0, self.edit_session))
    }
    /// Whether an IME pre-edit is currently shown for this Type-tool session.
    fn composing(&self) -> bool {
        self.preedit.is_some()
    }
    fn ime_caret(&self, cx: &ToolContext) -> Option<(Point, Point)> {
        let t = self.current(cx)?;
        let lay = self.layout(&t);
        let len = t.plain_text().len();
        // The candidate window follows the clause being converted, else the caret.
        let at = match &self.preedit {
            Some(p) => p.range.start + p.active.as_ref().map_or(0, |r| r.start),
            None => self.caret.min(self.anchor),
        };
        let (a, b) = vectorcraft_text::caret_position(&lay, at.min(len));
        let projection = Self::point_type_projection(cx, self.editing?, &t);
        Some((Self::page_point(&t, projection, a)?, Self::page_point(&t, projection, b)?))
    }
    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.prev_tool = None;
        self.pending_edit = None;
        self.loaded = None;
        self.edit_at_press = false;
        self.frames.get_mut().unwrap_or_else(|e| e.into_inner()).clear();
        self.finish(cx)
    }
    /// OK on the question about type in missing fonts started an edit the next poll begins.
    fn waiting(&self) -> bool {
        self.pending_edit.as_ref().is_some_and(|e| e.accepted)
    }
    fn poll(&mut self, cx: &ToolContext, _wait: bool) -> Vec<Action> {
        self.resume_edit(cx)
    }
    /// Editing ends when a command takes the text out of the selection (Deselect, another object
    /// picked in the Layers panel) or removes it. After an Undo that takes back a list typed
    /// characters started, the caret goes on after the characters, and after its Redo the caret
    /// goes before the paragraph's text. Text loaded from a port drops when its source type is
    /// gone, locked or hidden.
    fn after_command(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.loaded = self.loaded.filter(|text| text.has_source(cx));
        self.after_typed_list(cx);
        self.after_outside_command(cx);
        match self.editing {
            Some(id) if !Self::is_selected(cx, id) => self.finish(cx),
            _ => vec![],
        }
    }
    /// After `text.create` / `text.createInPath` the engine selects the new object; edit it. After
    /// `edit.undo` / `edit.redo` the caret goes to where the step changed the edited text. After
    /// `text.relayout` (type laid out again in other fonts), and `text.relayoutAfterCommand` (after
    /// a command whose change the tool notes itself), the caret stays within the edited text. The
    /// `batch.*` notices keep what a failed `command.batch` changed from staying ([`TypeTool::batch_notice`]).
    fn notify(&mut self, cx: &ToolContext, what: &str) {
        if matches!(what, "edit.undo" | "edit.redo") {
            self.after_history_step(cx, what == "edit.undo");
        } else if what == "text.relayout" {
            self.after_relayout(cx, true);
        } else if what == "text.relayoutAfterCommand" {
            self.after_relayout(cx, false);
        } else if what == super::PASTE {
            self.pasted(cx);
        } else if what == super::PASTE_STARTS {
            self.paste_starts(cx);
        } else if what == super::PASTE_FOLLOWED {
            self.paste_followed(cx);
        } else if what.starts_with("batch.") {
            self.batch_notice(what);
        } else if what == "text.editNew"
            && let Some(id) = cx.selection.objects.first().copied()
        {
            self.start_editing(id, 0);
            self.remember(cx);
            let t = Self::text(cx, id);
            self.fresh = t.filter(|t| matches!(t.kind, TextKind::Point)).map(|_| id);
            // Placeholder text comes selected: typing replaces it.
            self.caret = t.map_or(0, |t| edit::runs_len(&t.runs));
        }
    }
    /// `{editing, start, end, caret, anchor, typing, composing, markedRange?, story?}` — the Character panel styles
    /// `start..end`; `markedRange` is the IME's marked text; `story` lists the frames of a threaded story whose whole
    /// text Select All selected.
    fn options(&self) -> Value {
        match self.editing {
            Some(id) => {
                // Offsets may exceed the text after Select All; callers clamp to the text length.
                let (a, b) = self.sel();
                let mut o = json!({
                    "editing": id.0,
                    "start": a,
                    "end": b,
                    "caret": self.caret,
                    "anchor": self.anchor,
                    "typing": self.typing.is_some(),
                    "composing": self.preedit.is_some(),
                    "prevTool": self.prev_tool,
                });
                if let Some(p) = &self.preedit {
                    o["markedRange"] = json!({"start": p.range.start, "end": p.range.end});
                }
                // After Select All in threaded text, the frames whose whole text is selected too.
                if !self.story.is_empty() {
                    o["story"] = json!(self.story.iter().map(|f| f.0).collect::<Vec<_>>());
                }
                o
            }
            None => json!({"editing": null, "prevTool": self.prev_tool}),
        }
    }
    fn replace_text_reselection(&mut self, before: Option<DrawingSelection>) -> Option<DrawingSelection> {
        std::mem::replace(&mut self.before_new, before)
    }
    fn edits_new_type(&self) -> bool {
        self.fresh.is_some() && self.fresh == self.editing
    }
    fn set_new_type(&mut self, new_type: bool) {
        self.fresh = self.editing.filter(|_| new_type);
    }
    /// `select {start, end}` / `selectAll` / `copy` (with `runs` of the selection) /
    /// `commitTyping` (the caller commits the engine interaction) / `missingFontEdit {token, ok}`
    /// (the answer to the question about type in missing fonts; never a saved setting).
    fn set_option(&mut self, key: &str, v: &Value) {
        match key {
            "insertFont" => {
                self.insert_font = v
                    .get("family")
                    .and_then(Value::as_str)
                    .zip(v.get("style").and_then(Value::as_str))
                    .map(|(family, style)| (family.to_owned(), style.to_owned()));
            }
            // The Glyphs panel supplies the style of a run that replaces the marked text.
            "imeCommitStyle" => self.ime_commit_style = serde_json::from_value(v.clone()).ok(),
            "missingFontEdit" => {
                if let (Some(token), Some(ok)) = (v.get("token").and_then(Value::as_u64), v.get("ok").and_then(Value::as_bool)) {
                    self.answer_edit(token, ok);
                }
            }
            // Transient selection transferred between Type and Eyedropper; never a saved setting.
            "textSelection" => {
                if let (Some(id), Some(a), Some(b)) = (
                    v.get("editing").or_else(|| v.get("id")).and_then(Value::as_u64),
                    v.get("anchor").or_else(|| v.get("start")).and_then(Value::as_u64),
                    v.get("caret").or_else(|| v.get("end")).and_then(Value::as_u64),
                ) && let (Ok(a), Ok(b)) = (usize::try_from(a), usize::try_from(b))
                {
                    // Other characters of the same type object: it stays the type the tool made.
                    let same = self.editing == Some(NodeId(id));
                    if !same {
                        self.before_new = None;
                    }
                    let new_type = same && self.edits_new_type();
                    self.start_editing(NodeId(id), b);
                    self.set_new_type(new_type);
                    self.anchor = a;
                    // The frames of a threaded story whose whole text Select All selected.
                    let story: Vec<NodeId> =
                        v.get("story").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(NodeId).collect();
                    if story.len() >= 2 && story.contains(&NodeId(id)) {
                        self.story = story;
                    }
                }
            }
            "prevTool" | "previousTool" => {
                self.prev_tool = v.as_str().map(String::from);
            }
            // The canvas sets it before the press that puts the caret where a double-click with
            // another tool chose this one; never a saved setting.
            "editAtPress" => self.edit_at_press = v.as_bool().unwrap_or(false),
            "commitTyping" | "endTyping" => {
                self.typing = None;
                self.preedit = None;
            }
            // `{story: [id…], editing?: id}`: the frames of the threaded story being edited, in
            // thread order. The tool edits frame `editing` of them (default: the first), and the
            // whole story's text is selected.
            "selectAll" if self.editing.is_some() => {
                let story: Vec<NodeId> =
                    v.get("story").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(NodeId).collect();
                if story.len() >= 2
                    && let Some(first) = story.first().copied()
                {
                    let target = v.get("editing").and_then(Value::as_u64).map(NodeId).filter(|t| story.contains(t)).unwrap_or(first);
                    if self.editing != Some(target) {
                        self.start_editing(target, 0);
                    }
                    self.story = story;
                } else {
                    self.story.clear();
                }
                self.anchor = 0;
                self.caret = usize::MAX / 4;
            }
            "unmark" => self.preedit = None,
            "markedRange" if self.preedit.is_some() => {
                let at = |key: &str| usize::try_from(v.get(key)?.as_u64()?).ok();
                if let Some(p) = &mut self.preedit
                    && let (Some(start), Some(end)) = (at("start"), at("end"))
                {
                    p.range = start..end;
                    self.anchor = end;
                    self.caret = end;
                }
            }
            "select" if self.editing.is_some() => {
                let g = |k: &str| v.get(k).and_then(Value::as_u64).map(|x| x as usize);
                if let (Some(a), Some(b)) = (g("start"), g("end")) {
                    self.anchor = a;
                    self.caret = b;
                    self.story.clear();
                }
            }
            "copy" => {
                if let Some(copied) = copy_option(v) {
                    self.clipboard = copied;
                    self.from_clipboard = from_clipboard(v);
                    self.pasting = None;
                }
            }
            "stopEditing" => {
                self.typing = None;
                self.preedit = None;
                self.edit_none();
                self.fresh = None;
                // An option cannot restore the selection. Drop the pending restoration, including
                // the copy a dropped press could bring back.
                self.before_new = None;
                self.before_press = None;
                self.story.clear();
                self.prev_tool = None;
            }
            _ => {}
        }
    }
    /// The calls [`Self::set_option`] takes: `commitTyping`, `endTyping`, `selectAll` and
    /// `stopEditing` take any value, the others the shapes they read (`missingFontEdit` a whole-number
    /// `token` and a true or false `ok`).
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        let index = |a: &str, b: &str| v.get(a).or_else(|| v.get(b)).and_then(Value::as_u64).is_some();
        let ok = match key {
            "textSelection" => index("editing", "id") && index("anchor", "start") && index("caret", "end"),
            "select" => index("start", "start") && index("end", "end"),
            "prevTool" | "previousTool" => return crate::option_check::string_or_null(key, v),
            "copy" => copy_option(v).is_some(),
            "commitTyping" | "endTyping" | "selectAll" | "stopEditing" => true,
            "missingFontEdit" => v.get("token").and_then(Value::as_u64).is_some() && v.get("ok").and_then(Value::as_bool).is_some(),
            _ => return Err(crate::option_check::unknown(key)),
        };
        let shape = match key {
            "textSelection" => "{editing, anchor, caret} with whole numbers",
            "select" => "{start, end} with whole numbers",
            "missingFontEdit" => "{token, ok} with a whole number and true or false",
            _ => "a list of text runs, or {runs, paras, ruby, clipboard?} with `clipboard` true, false or {swatchConflict?, profileMismatch?}",
        };
        if ok { Ok(()) } else { Err(format!("`{key}` must be {shape}")) }
    }
    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = self.snap.guides().to_vec();
        if let (Some((_, s)), Some(d)) = (self.press, self.drag) {
            // The area being drawn (along the Constrain Angle's axes when one is set, as `on_up`
            // makes it) and its size.
            let size = match craft_geom::constrain_axes(cx.constrain_angle) {
                None => {
                    let r = Rect::from_points(s, d);
                    o.push(Overlay::Marquee(r));
                    r.size()
                }
                Some(axes) => {
                    let back = axes.inverse();
                    let r = Rect::from_points(back * s, back * d);
                    let mut path = r.to_path(0.1);
                    path.apply_affine(axes);
                    o.push(Overlay::Path { path, color: [79, 128, 255], width: 1.0, dashed: true });
                    r.size()
                }
            };
            if cx.measurement_labels {
                o.push(Overlay::Measure { p: d, text: cx.size_label(size.width, size.height) });
            }
        }
        o.extend(self.loaded.and_then(LoadedText::outline));
        // The other frames this call draws keep their layouts for the next call; the rest are dropped.
        let fonts = vectorcraft_text::layout_inputs();
        let mut now = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        let mut was = std::mem::take(&mut *now);
        // The ports of selected area type and type on a path, as many as show ([`PORTS_MAX`]), the
        // edited one's included.
        let shown = ports_shown(cx.doc, &cx.selection.objects);
        if shown {
            for id in cx.selection.objects.iter().filter(|id| Some(**id) != self.editing) {
                if let Some(t) = ported(cx.doc, *id) {
                    let lay = Self::frame_layout(&mut now, &mut was, fonts, *id, t);
                    ports(cx, *id, t, lay.overflow, &mut o);
                }
            }
        }
        let (Some(id), Some(t)) = (self.editing, self.current(cx)) else {
            // The edited type is no longer in the document.
            *self.cache.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return o;
        };
        let lay = self.layout(&t);
        let text = t.plain_text();
        let len = text.len();
        let projection = Self::point_type_projection(cx, id, &t);
        let page = |p| Self::page_point(&t, projection, p);
        let line = |a, b| Some((page(a)?, page(b)?));
        let caret_is_overset = |at| {
            if !matches!(&t.kind, TextKind::Area { .. }) || cx.doc.story_of(id).last() != Some(&id) {
                return false;
            }
            let Some(line) = lay.lines.last() else { return lay.overflow };
            if lay.overflow {
                // A soft return is part of its line; the caret just after it belongs to the next line.
                return at > line.end
                    || (line.start < line.end && at == line.end && text.get(..line.end).is_some_and(|before| before.ends_with('\u{2028}')));
            }
            // The empty paragraph after a final return can have no line without setting overflow.
            at > line.end && text.get(line.end..) == Some("\n")
        };
        let caret_line = |at, overset: bool| {
            if overset {
                return None;
            }
            let (a, b) = vectorcraft_text::caret_position(&lay, at);
            line(a, b).map(|(a, b)| Overlay::TextCaret { a, b, dashed: false, at })
        };
        // Frame / baseline path of the edited object.
        let frame: Option<BezPath> = match &t.kind {
            TextKind::Area { frame } => Some(frame.to_bezpath()),
            TextKind::OnPath { path, .. } => Some(path.to_bezpath()),
            TextKind::Point => None,
        };
        if let Some(mut f) = frame {
            f.apply_affine(t.xf);
            o.push(Overlay::Path { path: f, color: [79, 128, 255], width: 1.0, dashed: false });
        }
        let (a, b) = (self.caret.min(self.anchor).min(len), self.caret.max(self.anchor).min(len));
        if let Some(pe) = &self.preedit {
            // Marked text: a thin underline, a thick one under the clause being converted.
            let under = |o: &mut Vec<Overlay>, r: Range<usize>, width: f32| {
                for q in vectorcraft_text::selection_quads(&lay, r.start.min(len), r.end.min(len)) {
                    if let Some((left, right)) = line(q[3], q[2]) {
                        o.push(Overlay::Path { path: craft_geom::Line::new(left, right).to_path(0.1), color: [0, 0, 0], width, dashed: false });
                    }
                }
            };
            under(&mut o, pe.range.clone(), 1.0);
            match &pe.active {
                Some(r) if !r.is_empty() => under(&mut o, pe.range.start + r.start..pe.range.start + r.end, 2.5),
                _ => {
                    let at = pe.range.start + pe.active.as_ref().map_or(pe.range.len(), |r| r.start);
                    let at = at.min(len);
                    o.extend(caret_line(at, caret_is_overset(at)));
                }
            }
        } else if a == b {
            let at = self.caret.min(len);
            let overset = caret_is_overset(at);
            let primary = caret_line(at, overset);
            let primary_visible = primary.is_some();
            o.extend(primary);
            if !overset && let Some((top, bottom, primary_rtl)) = vectorcraft_text::alternate_caret_position(&lay, at) {
                if let Some((a, b)) = line(top, bottom) {
                    o.push(Overlay::TextCaret { a, b, dashed: true, at });
                }
                let (top, bottom) = vectorcraft_text::caret_position(&lay, at);
                let d = bottom - top;
                let toward = top + craft_geom::Vec2::new(d.y, -d.x) * if primary_rtl { -1.0 } else { 1.0 };
                if primary_visible
                    && let Some((a, b)) = line(top, toward)
                    && (b - a).hypot2() > 1e-12
                {
                    o.push(Overlay::TextCaret { a, b: a + (b - a).normalize() * cx.tol(4.0), dashed: false, at });
                }
            }
        } else {
            for q in vectorcraft_text::selection_quads(&lay, a, b) {
                if let [Some(a), Some(b), Some(c), Some(d)] = q.map(page) {
                    o.push(Overlay::TextSelection { quad: [a, b, c, d] });
                }
            }
        }
        // The whole story is selected: the other frames' text is highlighted too, also when the
        // edited frame holds no text.
        if self.preedit.is_none() {
            for f in self.story_others(cx) {
                let Some(other) = Self::text(cx, f) else { continue };
                let lay = Self::frame_layout(&mut now, &mut was, fonts, f, other);
                for q in vectorcraft_text::selection_quads(&lay, 0, edit::runs_len(&other.runs)) {
                    o.push(Overlay::TextSelection { quad: q.map(|p| other.xf * p) });
                }
            }
        }
        if let Some(id) = self.editing.filter(|id| shown && ported(cx.doc, *id).is_some()) {
            ports(cx, id, &t, lay.overflow, &mut o);
        }
        o
    }
    /// The pointer of the Type tool that a press would act as with the keys held, or, while a
    /// press is held, of the one it acts as ([`TypeTool::acting`]). Loaded with text it is the
    /// loaded text's, and over a port, which a press takes, the arrow.
    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        if let Some(text) = self.loaded {
            return text.cursor(cx, p);
        }
        if !self.busy() && self.port_text(cx, p).is_some() {
            return Cursor::Arrow;
        }
        let (mode, vertical) = match (self.press, self.held) {
            (Some(_), Some(held)) => held,
            _ => self.acting(m),
        };
        match (self.click_path(cx, p, mode), vertical) {
            (Some((_, false)), false) => Cursor::TypeArea,
            (Some((_, false)), true) => Cursor::TypeAreaVertical,
            (Some((_, true)), false) => Cursor::TypeOnPath,
            (Some((_, true)), true) => Cursor::TypeOnPathVertical,
            (None, false) => Cursor::Text,
            (None, true) => Cursor::TypeVertical,
        }
    }
    /// The type a click there would start to edit, or else the path it would set type in or along,
    /// with an arrow to the side the type takes when it goes along the path ([`PathSide::arrow`]).
    /// None over the type being edited, with the pointer loaded with text and over a port.
    fn hover_object(&self, cx: &ToolContext, p: Point, mods: Mods) -> Option<HoverTarget> {
        if self.loaded.is_some() || self.port_text(cx, p).is_some() {
            return None;
        }
        if let Some(id) = self.edit_starts_in(cx, p) {
            return Some(HoverTarget { id, arrow: None });
        }
        if self.editing.is_some() {
            // The click only ends the editing, or moves the caret.
            return None;
        }
        // No type is there, as [`TypeTool::click_path`] asks.
        let (id, on_path) = Self::in_path(cx, p, self.acting(mods).0)?;
        let arrow = if on_path { Self::side_of(cx, id, p).map(|s| s.arrow(cx.zoom)) } else { None };
        Some(HoverTarget { id, arrow })
    }
}
