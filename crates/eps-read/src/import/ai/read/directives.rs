use std::collections::{HashMap, HashSet, VecDeque};

use super::super::brush;
use super::art::{MESH_LINKS_LIMIT, four, sane, two};
use super::containers::{depth, drop_commented_copies};
use super::legacy_text::DEFINITION_TEXT_NOTES;
use super::ops::Dictionaries;
use super::placed_pdf::PlacedParts;
use super::profile::Foreign;
use super::raster::{end_hex, push_hex};
use super::types::{
    APPEARANCE_LEFT_OUT, DEFINITIONS_LEFT_OUT, FLIP, Kind, MAX_DEPTH, MAX_LISTED, MAX_NOTE, MAX_PATTERNS, MAX_PLACED_FOLDER, MAX_STACK,
    MAX_SUBREADERS, MAX_SYMBOLS, PLACED_FILES, PatternHead, Place, Raster, SKIPPED, STYLES_PAST_LIMIT, SymbolHead, VERSIONED_UNENDED,
};
use super::{Affine, Arc, BrushArtColors, FillRule, Global, Lexer, Node, NodeKind, PatternDef, Reader, Rect, Tok, V, marker, obj, paint};
use crate::import::ai::envelope::show_members;
use vectorcraft_doc::{Document, NodeId, Symbol, SymbolExportType, SymbolRegistration, cancel};
use vectorcraft_effects::preview::{Measure, bounds_in_with};

/// Maximum tolerance in points for pattern art extending past its tile, further limited to 1e-4
/// of the tile's shorter side.
const TILE_TOLERANCE: f64 = 1e-3;

/// The notes of a pattern's tile whose art shows past the tile, in a file with too many objects or in art
/// that is nested too deeply.
pub(super) const TILE_NOT_CLIPPED: &str = "a pattern's tile could not clip its art within the object limit";
pub(super) const DEEP_TILE_NOT_CLIPPED: &str = "a pattern's tile could not clip its art without nesting objects too deeply";

/// The comment that declares a file's large canvas scale.
const CANVAS_SCALE: &[u8] = b"%AI24_LargeCanvasScale:";

/// The large canvas scale in `v`, the value of its comment: `None` for one outside the range
/// Illustrator writes, which is left alone.
fn canvas_scale_in(v: &str) -> Option<f64> {
    v.trim().parse::<f64>().ok().filter(|n| (1.0..=100.0).contains(n))
}

/// Ends the read after a definition when the import is canceled: a definition whose own read a cancel
/// stopped is left out like any that can't be read, without an error.
fn definition_read() -> Result<(), String> {
    cancel::check().map_err(|e| e.to_string())
}

/// Records whether the definition `name`, read again or for the first time, `lost` something: `names` are
/// those that did.
fn note_loss(names: &mut HashSet<String>, name: &str, lost: bool) {
    if lost {
        names.insert(name.to_owned());
    } else {
        names.remove(name);
    }
}

impl<'a> Reader<'a> {
    pub(super) fn push(&mut self, v: V) -> Result<(), String> {
        if self.stack.len() >= MAX_STACK {
            return Err("it has too many values in a row".into());
        }
        self.stack.push(v);
        Ok(())
    }

    /// The operands of the operator being run (above the innermost dictionary's), taken off.
    pub(super) fn operands(&mut self) -> Vec<V> {
        let base = self.frames.last().map_or(0, |f| f.base).min(self.stack.len());
        self.stack.split_off(base)
    }

    pub(super) fn nums(vals: &[V]) -> Vec<f64> {
        vals.iter().filter_map(V::num).collect()
    }

    // ---- comments --------------------------------------------------------------------------

    /// Takes the header comment `c` when it is one that says how VectorCraft wrote the data.
    fn header_mark(&mut self, c: &[u8]) -> bool {
        use crate::ai_editing::{PATTERN_RASTER_CANVAS, SCRIBBLE_ANGLES, STRAIGHT_PREVIEWS, TEMPLATE_LAYERS_FLAGGED};
        let marks = [
            (PATTERN_RASTER_CANVAS, &mut self.pattern_raster_canvas),
            (TEMPLATE_LAYERS_FLAGGED, &mut self.template_layers_flagged),
            (SCRIBBLE_ANGLES, &mut self.scribble_angles_marked),
            (STRAIGHT_PREVIEWS, &mut self.straight_previews_marked),
        ];
        let Some((_, mark)) = marks.into_iter().find(|(text, _)| c == text.as_bytes()) else { return false };
        *mark = true;
        true
    }

    /// Do the previews of placed files have straight alpha, by the header's own comment or by its creator? They
    /// have colors multiplied by their alpha otherwise.
    pub(super) fn previews_have_straight_alpha(&self) -> bool {
        self.straight_previews_marked || self.straight_previews
    }

    /// Whether the comment `line` is a line of the hex record that follows a blend's or a brushed path's
    /// `XP`. The record ends with its last digit, or before a line that isn't one of its lines.
    fn plugin_record_line(&mut self, line: &str) -> bool {
        let brushed = self.brushed_path.as_mut().map(|p| &mut p.record);
        let Some((len, hex)) = self.blend_record.as_mut().or(brushed) else { return false };
        let is_hex = !line.is_empty() && line.bytes().all(|b| b.is_ascii_hexdigit());
        // As many digits as the record says it has, no more.
        let wanted = len.saturating_mul(2);
        if is_hex {
            let take = wanted.saturating_sub(hex.len()).min(line.len());
            hex.extend_from_slice(line.as_bytes().get(..take).unwrap_or_default());
        }
        if !is_hex || hex.len() >= wanted {
            self.end_blend();
            self.end_brushed_path();
        }
        is_hex
    }

    pub(super) fn comment(&mut self, c: &[u8], hidden: bool) -> Result<(), String> {
        let line = String::from_utf8_lossy(c);
        let line = line.trim_end();
        if self.plugin_record_line(line) {
            return Ok(());
        }
        if let Some(r) = self.raster.as_mut()
            && r.operands.is_some()
            && !line.is_empty()
            && line.bytes().all(|b| b.is_ascii_hexdigit())
        {
            push_hex(&mut r.samples, &mut r.half, line.as_bytes(), r.max);
            return Ok(());
        }
        // The header's comments (AI7 specification §2.1.1; DSC 3.0).
        let more = self.custom_more.take();
        if !self.header_done && self.frames.is_empty() {
            if self.string_comment(c, more) {
                return Ok(());
            }
            let bytes = c.trim_ascii_end();
            if let Some(v) = bytes.strip_prefix(b"%Creator:") {
                let creator = v.trim_ascii();
                self.symbols_own_size = crate::ai_editing::own_creator(creator);
                self.type_state.own_file |= creator.starts_with(b"VectorCraft ");
                self.crops_are_artboards = super::document::crops_are_artboards(creator);
                // `Adobe Illustrator(R) 24.0` and the like.
                const ILLUSTRATOR: &[u8] = b"Adobe Illustrator"; // brand-ok: the creator line the files have
                self.illustrator_creator = creator.strip_prefix(ILLUSTRATOR).is_some_and(|rest| matches!(rest, [] | [b' ' | b'(', ..]));
                self.straight_previews = self.illustrator_creator;
                return Ok(());
            }
            if let Some(v) = bytes.strip_prefix(b"%DocumentSuppliedResources:") {
                self.type_state.own_file |= v.trim_ascii().strip_prefix(b"procset ") == Some(crate::legacy_ai::PROCSET.as_bytes());
                return Ok(());
            }
            if self.header_mark(bytes) {
                return Ok(());
            }
            if bytes == b"%EndComments" {
                self.header_done = true;
            }
        }
        if self.note_comment(c) {
            return Ok(());
        }
        let m = marker(line);
        // A pattern's definition. One inside another's isn't read, and the outer tile is then incomplete.
        if m == "BeginPattern" && self.symbol.is_none() {
            let section = self.section("EndPattern")?;
            if self.pattern.is_some() {
                self.unsupported.insert("patterns inside patterns".into());
            } else {
                self.define_pattern(section);
            }
            return definition_read();
        }
        if m == "BeginSymbol" {
            let art_space = line.starts_with("AI10_");
            let section = self.section("EndSymbol")?;
            if art_space {
                self.define_symbol_in_art_space(section);
            } else {
                self.define_symbol(section);
            }
            return definition_read();
        }
        if m == "BeginSymbolList" {
            let section = self.section("EndSymbolList")?;
            self.symbol_list(section);
            return Ok(());
        }
        // Brushes and their art (those in a pattern's or a brush's art aren't read).
        if m == "BeginPluginObject" && self.pattern.is_none() {
            let section = self.section("EndPluginObject")?;
            self.plugin_object(section);
            return Ok(());
        }
        if m == "BeginBrushPattern" && self.pattern.is_none() {
            let section = self.section("EndBrushPattern")?;
            self.define_brush_art(section);
            return definition_read();
        }
        if m == "BeginArtStyles" {
            let section = self.section("EndArtStyles")?;
            // GUARDS: a definition's art takes the file's art styles and hands them back, so a
            // section inside it would replace the file's own.
            if self.subreader_depth == 0 {
                // Art read so far may paint with the patterns of the styles this section replaces.
                let painted: Vec<String> = self.style_patterns().cloned().collect();
                self.painted_patterns.extend(painted);
                let writer = crate::import::ai::style::StyleWriter { own: self.symbols_own_size, clockwise_scribbles: self.clockwise_scribbles() };
                self.styles = crate::import::ai::style::art_styles_in(section, &mut self.names, self.styles_ppi, writer);
                self.read_arrowheads(false);
            }
            return Ok(());
        }
        if m == "BeginArtStyleList" {
            let section = self.section("EndArtStyleList")?;
            self.style_list = crate::import::ai::style::art_style_list(section);
            self.style_list_filled = Some(section.iter().any(|b| !b.is_ascii_whitespace()));
            return Ok(());
        }
        if m == "BeginPalette" {
            let section = self.section("EndPalette")?;
            self.palette = crate::import::ai::palette::palette(section, &mut self.names);
            return Ok(());
        }
        if m == "BeginEncoding" {
            self.type_state.encoding_comment(line);
            let section = self.section("EndEncoding")?;
            self.encoding_section(section);
            return Ok(());
        }
        // Versioned content holds alternatives of the same art, the newest first: the first is
        // read, and the next one (`%AI17_Alternate_Content`, or `…_if_version_gt:` for a version
        // in between) starts what is skipped, up to the end of the block, nested blocks included.
        if m.starts_with("Alternate_Content") {
            let at = self.lex.offset();
            if self.skip_to("End_Versioned_Content").is_err() {
                // A block that doesn't end: the rest of the file is read rather than lost.
                self.lex.seek(at);
                self.warn(VERSIONED_UNENDED);
            }
            return Ok(());
        }
        if let Some((_, end)) = SKIPPED.iter().find(|(b, _)| *b == m) {
            return self.skip_to(end);
        }
        match m {
            "%BeginProlog" => return self.skip_to("%EndProlog"),
            "%BeginResource" => return self.skip_to("%EndResource"),
            // The art ends with the page.
            "%PageTrailer" | "%Trailer" => {
                self.done = true;
                return Ok(());
            }
            _ => {}
        }
        if line.starts_with("AI5_BeginLayer") {
            return self.begin_layer();
        }
        self.placed_file_comment(line);
        if line.starts_with("AI5_BeginRaster") {
            // An `XG` outside a raster object names no image in it.
            self.image_link = None;
            self.count_open_image();
            let next = Raster { hidden: self.gs.hidden && !self.in_compound(), on_hidden_lines: hidden, ..Raster::default() };
            self.images_incomplete |= self.raster.replace(next).is_some();
        } else if line.starts_with("AI5_EndRaster") {
            // A file `XG` named in this raster object is no later one's.
            self.image_link = None;
            if self.raster.as_ref().is_some_and(|r| r.operands.is_none() && !r.header_read) {
                self.images_incomplete = true;
                self.count_open_image();
            }
            let raster = self.raster.take();
            if let Some(Raster { operands: Some(vals), mut samples, half, max, space, ink, .. }) = raster {
                end_hex(&mut samples, half, max);
                // The image's color space (`XN`) and ink (`XC`) stay for `image_from` to read.
                self.raster = Some(Raster { space, ink, ..Raster::default() });
                self.image_hidden = hidden;
                let read = self.image_from(vals, &samples, true);
                self.image_hidden = false;
                self.raster = None;
                return read;
            }
        } else if line.starts_with("AI5_BeginPlace") {
            // One that is still open (no `~` ended it) isn't read.
            let unseen = hidden || self.gs.hidden || !self.containers_show();
            if let Some(open) = self.place.replace(Place { hidden: unseen, ..Place::default() }) {
                // The state is the next file's by now, so this one counts whether or not it was hidden.
                self.skip_whatever_shows(open.hidden);
                self.unreadable(PLACED_FILES, open.hidden);
            }
        } else if line.starts_with("AI5_EndPlace") {
            // No `~` ended it: its preview, or a box in its place, stands for it.
            if let Some(p) = self.place.as_mut() {
                p.unterminated = true;
                self.end_place(hidden)?;
            }
        } else if m == "BeginPlacedRelativePath" {
            let at = self.stack.len();
            if let Some(p) = self.place.as_mut() {
                p.folder_at = Some(at);
            }
        } else if m == "EndPlacedRelativePath" {
            // The folder is the string between the markers, taken off the stack.
            let base = self.frames.last().map_or(0, |f| f.base);
            if let Some(at) = self.place.as_mut().and_then(|p| p.folder_at.take()).filter(|at| (base..=self.stack.len()).contains(at)) {
                let vals = self.stack.split_off(at);
                if let Some(p) = self.place.as_mut() {
                    p.folder = vals
                        .iter()
                        .find_map(|v| if let V::Str(s) = v { Some(super::obj::text(s)) } else { None })
                        .filter(|f| f.len() <= MAX_PLACED_FOLDER);
                }
            }
        } else if self.frames.is_empty()
            && let Some(v) = line.strip_prefix("%HiResBoundingBox:")
        {
            self.hires = four(v).or(self.hires);
        } else if self.frames.is_empty()
            && let Some(v) = line.strip_prefix("%BoundingBox:")
        {
            self.bbox = four(v).or(self.bbox);
        } else if let Some(v) = line.strip_prefix("AI3_Cropmarks:") {
            let n: Vec<f64> = v.split_whitespace().filter_map(|w| w.parse().ok()).collect();
            if let [x0, y0, x1, y1] = n.as_slice() {
                let r = Rect::new(*x0, *y0, *x1, *y1);
                if sane(r) {
                    self.cropmarks = Some(r);
                }
            }
        } else if self.frames.is_empty()
            && let Some(v) = line.strip_prefix("AI5_RulerUnits:")
            && let Ok(n) = v.trim().parse::<u8>()
        {
            self.ruler_units = Some(n);
        } else if self.frames.is_empty()
            && let Some(v) = line.strip_prefix("AI5_FileFormat")
        {
            self.file_format = true;
            // Version 10, whose format is 6.0, is the first that writes `Xw`.
            self.says_hidden = !v.trim().parse::<f64>().is_ok_and(|format| format < 6.0);
        } else if let Some(v) = line.strip_prefix("AI5_ArtSize:") {
            self.art_size = two(v);
        } else if let Some(v) = line.strip_prefix("AI3_TemplateBox:").or_else(|| line.strip_prefix("%TemplateBox:")) {
            // The center of the box (a file without a template writes it with no width or height).
            self.template_center = four(v).map(|[x0, y0, x1, y1]| ((x0 + x1) / 2.0, (y0 + y1) / 2.0)).or_else(|| two(v));
            self.template = four(v).or(self.template);
        } else if let Some(v) = line.strip_prefix("AI24_LargeCanvasScale:") {
            self.large_canvas_scale(v);
        } else if let model @ Some(_) = super::cmyk_model(line) {
            // The data is read again in the mode given.
            self.done |= self.mode_assumed && self.color_model != model;
            self.set_color_model(model);
            self.cmyk_header = model == Some(true);
        }
        Ok(())
    }

    /// `%%FileType:` and `%%IncludeFile:` in a placed file: its kind, and that it is only named.
    fn placed_file_comment(&mut self, line: &str) {
        let Some(p) = self.place.as_mut() else { return };
        if let Some(kind) = line.strip_prefix("%FileType:") {
            p.raster = kind.trim() == "1";
        }
        p.named |= line.starts_with("%IncludeFile:");
    }

    /// `%AI24_LargeCanvasScale:` with its value `v`.
    fn large_canvas_scale(&mut self, v: &str) {
        // Illustrator's Large Canvas writes the editing data (art and boxes) at 1/N scale, N
        // being this; the printed page applies the same factor, so the art reaches the page's
        // size once it is applied to the art space ([`Self::ensure_space`]).
        if let Some(n) = canvas_scale_in(v) {
            self.canvas_scale = n;
            if let Some(scale) = &mut self.large_canvas {
                *scale = n;
            } else {
                // The layers are read at the file's size, and the caller draws them this many times
                // as large when that fits the page.
                self.outlines.scale = n;
            }
        }
    }

    /// The large canvas scale the file declares before its layers, for a definition read now: the
    /// declaration can come after the definitions, which the document draws at that scale all the
    /// same. What is left to read is searched once, up to the first layer or the end of the page,
    /// without the documents it includes (a placed file declares a scale of its own) and the
    /// sections whose comments [`Self::comment`] doesn't read.
    pub(super) fn scale_for_definitions(&mut self) -> f64 {
        if let Some(scale) = self.definitions_scale {
            return scale;
        }
        // The marker of line `line`; one with no `%` has none.
        let marker_of = |line: &[u8]| {
            let comment = line.strip_prefix(b"%_").unwrap_or(line).strip_prefix(b"%")?;
            // More than the longest marker takes.
            let head = String::from_utf8_lossy(comment.get(..64).unwrap_or(comment));
            Some(marker(&head).to_owned())
        };
        let mut scale = self.canvas_scale;
        let mut lines = self.lex.rest().split(|b| matches!(b, b'\r' | b'\n'));
        let mut unended = false;
        while let Some(line) = lines.next() {
            let line = line.strip_prefix(b"%_").unwrap_or(line);
            if line.starts_with(b"%AI5_BeginLayer") {
                break;
            }
            if let Some(v) = line.strip_prefix(CANVAS_SCALE) {
                scale = std::str::from_utf8(v).ok().and_then(canvas_scale_in).unwrap_or(scale);
                continue;
            }
            let Some(m) = marker_of(line) else { continue };
            let versioned = m.starts_with("Alternate_Content");
            let (begin, end) = match m.as_str() {
                "%PageTrailer" | "%Trailer" => break,
                "%BeginDocument" => ("%BeginDocument", "%EndDocument"),
                "%BeginProlog" => ("", "%EndProlog"),
                "%BeginResource" => ("", "%EndResource"),
                "BeginPalette" => ("", "EndPalette"),
                _ if versioned && !unended => ("Begin_Content_if_version_gt", "End_Versioned_Content"),
                m => match SKIPPED.iter().find(|(b, _)| *b == m) {
                    Some(section) => *section,
                    None => continue,
                },
            };
            let after = lines.clone();
            let mut depth = 0;
            let ends = lines.any(|l| marker_of(l).is_some_and(|m| super::closes(begin, end, &mut depth, &m)));
            // Versioned content that doesn't end is read, as the reader reads it.
            if versioned && !ends {
                (lines, unended) = (after, true);
            }
        }
        self.definitions_scale = Some(scale);
        scale
    }

    /// The scale [`Self::finish`] draws symbols' art at: a Large Canvas copy's, except in data
    /// VectorCraft wrote.
    pub(super) fn symbol_scale(&self) -> Option<f64> {
        self.large_canvas.filter(|s| *s != 1.0 && !self.symbols_own_size)
    }

    /// `%AI3_Note:` (or `%%Note:`) sets the note of the paths that follow, an empty one clearing it,
    /// and `%AI5_NoteMore:` adds a line to it. The text is kept as written, up to [`MAX_NOTE`]
    /// characters.
    fn note_comment(&mut self, c: &[u8]) -> bool {
        let (text, more) = if let Some(t) = c.strip_prefix(b"AI3_Note:").or_else(|| c.strip_prefix(b"%Note:")) {
            (t, false)
        } else if let Some(t) = c.strip_prefix(b"AI5_NoteMore:") {
            (t, true)
        } else {
            return false;
        };
        // Only as much of the line as the note can keep is decoded; a UTF-8 character the cut
        // splits is left out.
        let mut head = text.get(..text.len().min(4 * MAX_NOTE)).unwrap_or(text);
        if head.len() < text.len()
            && let Err(e) = std::str::from_utf8(head)
            && e.error_len().is_none()
        {
            head = head.get(..e.valid_up_to()).unwrap_or(head);
        }
        let text = super::obj::text(head);
        match (&mut self.gs.note, more) {
            (Some(note), true) => {
                note.push('\n');
                note.push_str(&text);
            }
            // A continuation with no note to continue.
            (None, true) => return true,
            (note, false) => *note = Some(text),
        }
        if let Some(note) = self.gs.note.as_mut()
            && let Some((at, _)) = note.char_indices().nth(MAX_NOTE)
        {
            note.truncate(at);
        }
        true
    }

    /// Read header comment `c` when it is one that holds a string the document uses, or a `%%+` line of
    /// one: `more`, of custom colors (CMYK when true). A string that a full line doesn't end goes on
    /// in the next `%%+` lines.
    fn string_comment(&mut self, c: &[u8], more: Option<bool>) -> bool {
        let next = c.strip_prefix(b"%+");
        if let Some(kind) = self.open_comment.as_ref().map(|open| open.kind) {
            if let Some(v) = next {
                self.string_lines(kind, VecDeque::from([(kept_line(v.strip_prefix(b" ").unwrap_or(v)), is_full(c))]));
                return true;
            }
            self.end_open_comment();
            self.custom_more = None;
        }
        let (kind, v) = if let (Some(cmyk), Some(v)) = (more, next) {
            (StringComment::Color { cmyk }, v)
        } else if let Some(v) = c.strip_prefix(b"%CMYKCustomColor:") {
            (StringComment::Color { cmyk: true }, v)
        } else if let Some(v) = c.strip_prefix(b"%RGBCustomColor:") {
            (StringComment::Color { cmyk: false }, v)
        } else if let Some(v) = c.strip_prefix(b"%For:") {
            (StringComment::For, v)
        } else {
            return false;
        };
        if is_full(c) && !(OpenComment { kind, lines: Vec::new(), size: 0, depth: 0 }).ends_in(v) {
            self.string_lines(kind, VecDeque::from([(kept_line(v), true)]));
        } else {
            self.whole_comment(kind, v);
        }
        true
    }

    /// Read the values `lines` of header comments of kind `kind`, each with whether its line is full,
    /// after the lines of [`Self::open_comment`]. A string that they don't end stays open there when the
    /// last line is full.
    fn string_lines(&mut self, kind: StringComment, mut lines: VecDeque<(Vec<u8>, bool)>) {
        while let Some((line, full)) = lines.pop_front() {
            let mut open = self.open_comment.take().unwrap_or(OpenComment { kind, lines: Vec::new(), size: 0, depth: 0 });
            let ended = open.add(line);
            if ended || (!full && open.lines.len() == 1) {
                self.whole_comment(kind, &open.lines.concat());
            } else if full && open.size <= MAX_OPEN {
                self.open_comment = Some(open);
            } else {
                self.unended_string(open, full, &mut lines);
            }
        }
    }

    /// Leave out the string of `open`, which no line ends, the last one full or not (`full`). The lines after
    /// its first can hold colors of their own: they go to the front of `lines`. Past [`MAX_CUSTOM_COLORS`]
    /// such strings only the last line does.
    fn unended_string(&mut self, open: OpenComment, full: bool, lines: &mut VecDeque<(Vec<u8>, bool)>) {
        self.whole_comment(open.kind, &open.lines.concat());
        if !matches!(open.kind, StringComment::Color { .. }) {
            return;
        }
        let last = open.lines.len().saturating_sub(1);
        let from = if self.unended_strings < MAX_CUSTOM_COLORS { 1 } else { last.max(1) };
        self.unended_strings += 1;
        for (i, line) in open.lines.into_iter().enumerate().skip(from).rev() {
            lines.push_front((line, full || i < last));
        }
    }

    /// Read a header comment whose string goes on when nothing follows it.
    pub(super) fn end_open_comment(&mut self) {
        if let Some(open) = self.open_comment.take() {
            let (kind, mut lines) = (open.kind, VecDeque::new());
            self.unended_string(open, false, &mut lines);
            self.string_lines(kind, lines);
        }
    }

    /// Read a header comment of kind `kind` with its value `v`, the lines it goes on in included.
    fn whole_comment(&mut self, kind: StringComment, v: &[u8]) {
        match kind {
            StringComment::Color { cmyk } => self.custom_color(v, cmyk),
            // `(username) (organization)`: the user who created the file.
            StringComment::For if self.author.is_none() => {
                self.author = ps_string(v).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            }
            StringComment::For => {}
        }
    }

    /// A custom color of the header, `cyan magenta yellow black (name)` (`cmyk`) or
    /// `red green blue (name)`, each component from 0 to 1. One written otherwise isn't kept.
    fn custom_color(&mut self, v: &[u8], cmyk: bool) {
        self.custom_more = Some(cmyk);
        if self.custom_colors.len() >= MAX_CUSTOM_COLORS {
            self.custom_colors_left_out = true;
            return;
        }
        let Some(open) = v.iter().position(|&b| b == b'(') else { return };
        let (Some(head), Some(name)) = (v.get(..open), v.get(open..).and_then(ps_bytes)) else {
            self.custom_colors_left_out = true;
            return;
        };
        // One more than a color has, so that too many are seen.
        let parts: Vec<Option<f32>> = head
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty())
            .take(5)
            .map(|w| std::str::from_utf8(w).ok()?.parse::<f32>().ok().filter(|n| (0.0..=1.0).contains(n)))
            .collect();
        let color = match parts.as_slice() {
            [Some(c), Some(m), Some(y), Some(k)] if cmyk => vectorcraft_color::Color::cmyk(*c, *m, *y, *k),
            [Some(r), Some(g), Some(b)] if !cmyk => vectorcraft_color::Color::rgb(*r, *g, *b),
            _ => return,
        };
        let whole = self.names.whole_bytes(&name);
        if !self.listed_inks.contains(&whole) {
            if self.listed_inks.len() < MAX_CUSTOM_COLORS {
                self.listed_inks.push(whole);
            } else {
                self.custom_colors_left_out = true;
            }
        }
        let name = self.names.swatch_bytes(&name);
        if !name.trim().is_empty() && !self.custom_colors.iter().any(|n| n.name == name) {
            // A gradient or pattern defined after it does not take its swatch's name.
            self.global_names.reserve(&name);
            self.custom_colors.push(super::Named { name, color, rgb: None, tint: 1.0, spot: true });
        }
    }

    /// Skip to the comment with marker `end` (sections of the same kind nested in it count, and
    /// versioned content in an alternate).
    fn skip_to(&mut self, end: &str) -> Result<(), String> {
        self.section(end).map(|_| ())
    }

    /// [`Self::skip_to`] → what was skipped, up to the comment that ends it. ASCII85 data in comment
    /// lines is skipped past as [`Self::add_object_entry`] skips it.
    fn section(&mut self, end: &str) -> Result<&'a [u8], String> {
        let begin = SKIPPED.iter().find(|(_, e)| *e == end).map_or("", |(b, _)| *b);
        let begin = if end == "End_Versioned_Content" { "Begin_Content_if_version_gt" } else { begin };
        let start = self.lex.offset();
        let mut depth = 0usize;
        let mut dictionaries = Dictionaries::default();
        loop {
            let before = self.lex.offset();
            let Some(t) = self.lex.next_token() else { break };
            dictionaries.pass(&t.tok, &mut self.lex, Some((begin, end)));
            if let Tok::Comment(c) = t.tok {
                let line = String::from_utf8_lossy(c);
                let m = marker(&line);
                if !begin.is_empty() && m == begin {
                    depth += 1;
                } else if m == end {
                    if depth == 0 {
                        return Ok(self.lex.slice(start, before));
                    }
                    depth -= 1;
                }
            }
        }
        Err(format!("its section ending with `%{end}` doesn't end"))
    }

    /// A pattern's definition (`section`: what follows `%AI3_BeginPattern`), read by a reader of its
    /// own into a pattern swatch, its art in the pattern's space (y down). Type in its art is kept as
    /// empty text slots, which the import fills from the file's text document, and type in the legacy
    /// format (`To` … `TO`) as text objects. A definition it can't
    /// read whole (an operator it doesn't know, type it can't place, a pattern it doesn't have,
    /// unbalanced groups, no tile) isn't kept: art
    /// filled with it can't be read.
    fn define_pattern(&mut self, section: &[u8]) {
        if self.subreader_depth >= MAX_SUBREADERS {
            return;
        }
        if self.pattern_tiles.len() >= MAX_PATTERNS {
            self.warn(DEFINITIONS_LEFT_OUT);
            return;
        }
        match legacy_pattern(section) {
            Legacy::No => {}
            Legacy::Malformed(name) => {
                let name = obj::Names::new(self.names.encoding).paint_bytes(&name, obj::ReadAs::PATTERN);
                self.global_names.pattern_unread(name);
                return;
            }
            Legacy::Yes(def) => return self.define_legacy_pattern(&def),
        }
        let mut sub = Reader::new(section);
        sub.names = self.names.part();
        sub.set_color_model(self.color_model);
        sub.subreader_depth = self.subreader_depth + 1;
        sub.pattern = Some(PatternHead::default());
        sub.tile_images_about_canvas = self.illustrator_creator || (self.symbols_own_size && self.pattern_raster_canvas);
        // The gradients and art styles defined so far and the names given, lent (and the gradients
        // it defines kept).
        sub.gradients = std::mem::take(&mut self.gradients);
        sub.global_names = std::mem::take(&mut self.global_names);
        sub.styles = std::mem::take(&mut self.styles);
        sub.arrowheads = std::mem::take(&mut self.arrowheads);
        sub.nodes = self.nodes;
        sub.template = self.template;
        let placed = self.placed_images.bytes;
        self.lend_budgets(&mut sub);
        let read = sub.open(Kind::Group, false).and_then(|()| sub.run());
        self.take_back_budgets(&mut sub);
        self.take_back_objects(&sub, &read);
        self.gradients = std::mem::take(&mut sub.gradients);
        self.names.absorb(std::mem::take(&mut sub.names));
        self.global_names = std::mem::take(&mut sub.global_names);
        self.styles = std::mem::take(&mut sub.styles);
        self.arrowheads = std::mem::take(&mut sub.arrowheads);
        // Unread art in the definition, hidden or not, leaves the tile incomplete.
        let whole = read.is_ok()
            && sub.unsupported.is_empty()
            && sub.unknown.is_empty()
            && sub.unread.is_empty()
            && sub.hidden_unread.is_empty()
            && sub.text.is_none()
            && sub.frames.len() == 1;
        if !self.keep_pattern(sub, whole, false) {
            self.placed_images.forget_since(placed);
        }
    }

    /// A definition in the version 7 form ([`legacy_pattern`]), read layer by layer into one group:
    /// each layer's colors (`@`) set the state its tile string (`&`) is read with, or the fill of the
    /// tile's box (`_ &`). Each layer starts from the state the definition starts with.
    fn define_legacy_pattern(&mut self, def: &LegacyPattern) {
        let mut sub = Reader::new(b"");
        sub.names = self.names.part();
        sub.set_color_model(self.color_model);
        sub.subreader_depth = self.subreader_depth + 1;
        let name = self.names.paint_bytes(&def.name, obj::ReadAs::PATTERN);
        sub.pattern = Some(PatternHead { taken: true, name, tile: Some(def.tile) });
        sub.gradients = std::mem::take(&mut self.gradients);
        sub.global_names = std::mem::take(&mut self.global_names);
        sub.styles = std::mem::take(&mut self.styles);
        sub.arrowheads = std::mem::take(&mut self.arrowheads);
        sub.nodes = self.nodes;
        sub.template = self.template;
        let placed = self.placed_images.bytes;
        self.lend_budgets(&mut sub);
        let mut read = sub.open(Kind::Group, false);
        for layer in &def.layers {
            if read.is_err() {
                break;
            }
            read = sub.pattern_layer(layer, def.tile);
        }
        self.take_back_budgets(&mut sub);
        self.take_back_objects(&sub, &read);
        self.gradients = std::mem::take(&mut sub.gradients);
        self.global_names = std::mem::take(&mut sub.global_names);
        self.styles = std::mem::take(&mut sub.styles);
        self.arrowheads = std::mem::take(&mut sub.arrowheads);
        self.names.absorb(std::mem::take(&mut sub.names));
        let whole = read.is_ok()
            && sub.unsupported.is_empty()
            && sub.unknown.is_empty()
            && sub.unread.is_empty()
            && sub.hidden_unread.is_empty()
            && sub.frames.len() == 1;
        if !self.keep_pattern(sub, whole, true) {
            self.placed_images.forget_since(placed);
        }
    }

    /// One layer of a definition in the version 7 form, read into the definition's group.
    fn pattern_layer(&mut self, layer: &'a LegacyLayer, tile: Rect) -> Result<(), String> {
        self.gs = self.fresh_state();
        // The default type attributes, with the fonts and encodings of the file.
        self.type_state = self.type_state.lend();
        self.pending_fill = None;
        self.pending_stroke = None;
        self.pending_unread_fill = false;
        self.pending_unread_stroke = false;
        self.instance = None;
        self.end_path_quietly();
        self.validate_pattern_colors(&layer.color)?;
        self.run_string(&layer.color)?;
        match &layer.tile {
            Some(art) => self.run_string(art)?,
            None => {
                let corner = |x: f64, y: f64| [V::Num(x), V::Num(y)];
                self.path_op("m", &corner(tile.x0, tile.y0))?;
                for (x, y) in [(tile.x0, tile.y1), (tile.x1, tile.y1), (tile.x1, tile.y0)] {
                    self.path_op("L", &corner(x, y))?;
                }
                self.paint("f", false, false)?;
            }
        }
        // A path the layer leaves unpainted paints nothing.
        self.end_path_quietly();
        Ok(())
    }

    /// Checks the operators and color operands in a pattern layer's color string.
    fn validate_pattern_colors(&mut self, color: &[u8]) -> Result<(), String> {
        let mut lex = Lexer::new(color);
        let mut vals = vec![];
        while let Some(t) = lex.next_token() {
            match t.tok {
                Tok::Num(v) => vals.push(V::Num(v)),
                Tok::Str(s) | Tok::Hex(s) => vals.push(V::Str(s)),
                Tok::Word(b"O" | b"R") => {
                    if !matches!(vals.as_slice(), [V::Num(0.0 | 1.0)]) {
                        return Err("a pattern layer's overprint has an unreadable operand".into());
                    }
                    vals.clear();
                }
                Tok::Word(w) if LAYER_COLOR_OPS.contains(&w) => {
                    if matches!(w, b"Xx" | b"XX" | b"Xk" | b"XK") && !matches!(vals.as_slice(), [.., V::Str(_), V::Num(_), V::Num(0.0 | 1.0 | 2.0)]) {
                        return Err("a pattern layer's color has an unreadable model".into());
                    }
                    let op = std::str::from_utf8(w).unwrap_or_default();
                    if paint::color_op_in(op, &vals, &mut self.names).is_none() {
                        return Err("a pattern layer's color has unreadable operands".into());
                    }
                    vals.clear();
                }
                _ => return Err("a pattern layer's colors hold something else".into()),
            }
        }
        Ok(())
    }

    /// Run this reader on one of a pattern layer's strings, which must end everything it starts.
    fn run_string(&mut self, bytes: &'a [u8]) -> Result<(), String> {
        let depth = self.frames.len();
        self.lex = super::Lexer::new(bytes);
        let read = self.run();
        let open = self.done
            || self.frames.len() != depth
            || self.stack.iter().any(|v| matches!(v, V::Mark))
            || !self.marks.is_empty()
            || self.text.is_some()
            || self.raster.is_some()
            || self.place.is_some()
            || self.mesh.is_some()
            || self.gradient_def.is_some();
        self.stack.clear();
        self.marks.clear();
        read?;
        if open {
            return Err("a pattern layer doesn't end what it starts".into());
        }
        Ok(())
    }

    /// Keep the pattern `sub` read, when it read it `whole`, as a pattern swatch; `v7` when it was
    /// defined in the version 7 form. Returns whether it is kept.
    fn keep_pattern(&mut self, mut sub: Box<Reader<'_>>, whole: bool, v7: bool) -> bool {
        // A placed PDF left out makes the tile incomplete when the page's art can take the place of
        // what the pattern paints. Without page art, that would leave the whole file unread, so the
        // tile is kept without the PDF, with the warning.
        let without_foreign = sub.foreign_incomplete && self.page_art;
        // Both open rasters and images dropped earlier leave the tile incomplete.
        let whole = whole && sub.raster.is_none() && !sub.images_incomplete && !without_foreign;
        // Type that lost its art style's drawing, and warped type, which is checked against its look on
        // the layers only, would draw otherwise.
        let whole = whole && sub.type_left_plain.is_empty() && sub.warped_type.is_empty();
        let Some(head) = sub.pattern.take() else { return false };
        // A graph after this one that names it as its design takes the design this one defines.
        self.graph_designs.remove(&head.name);
        self.design_art.remove(&head.name);
        self.built_designs.remove(&head.name);
        let tile = head.tile.filter(|t| whole && sane(*t) && t.width() > 0.0 && t.height() > 0.0);
        // Only the import of a file's layers fills the text slots of a tile's type, as of a symbol's
        // ([`Self::define_symbol`]).
        let unfilled = |n: &Node| self.defs_only && (holds_text_slot(n, 0) || masks_with_text_slot(n, 0));
        let read = tile.zip(sub.frames.pop()).filter(|(_, frame)| !frame.children.is_empty());
        self.typed_tile_left_out |= read.as_ref().is_some_and(|(_, frame)| frame.children.iter().any(unfilled));
        let Some((tile, frame)) = read.filter(|(_, frame)| !frame.children.iter().any(unfilled)) else {
            // A later definition owns the name even when its artwork cannot be kept.
            self.pattern_tiles.remove(&head.name);
            self.v7_patterns.remove(&head.name);
            let shown = self.global_names.get(Global::Pattern, &head.name);
            self.doc.patterns.retain(|p| p.name != shown);
            self.pattern_looks.remove(shown);
            self.pattern_appearance_left_out.remove(shown);
            self.pattern_styles_past_limit.remove(shown);
            if head.tile.is_some() {
                self.global_names.pattern_unread(head.name);
            }
            // Why the swatch is missing.
            if without_foreign {
                for w in sub.warnings.iter().filter(|w| *w != APPEARANCE_LEFT_OUT && *w != STYLES_PAST_LIMIT) {
                    self.warn(w);
                }
            }
            return false;
        };
        let mut read: Vec<Arc<Node>> = frame.children.into_iter().map(Arc::new).collect();
        drop_commented_copies(&mut read, &sub.hidden_ids, &Default::default(), std::iter::empty());
        let art: Vec<Arc<Node>> = read.iter().map(|n| Arc::new(self.copy_from(n, &sub.foreign_groups, &sub.alpha_masked))).collect();
        // The objects of the art linked to graphic styles, and what the import fills its text slots
        // with, by their ids in the document.
        let typed = !(sub.slot_names.is_empty() && sub.slot_frames.is_empty() && sub.painted_frames.is_empty() && sub.type_clips.is_empty());
        if typed || !sub.style_links.is_empty() {
            let mut ids = HashMap::new();
            for (read, kept) in read.iter().zip(&art) {
                pair_ids(read, kept, &mut ids, 0);
            }
            self.painted_frames.extend(sub.painted_frames.drain().flat_map(|(id, frame)| for_copies(&ids, id, frame)));
            self.ungrouped_looks.extend(sub.ungrouped_looks.drain().flat_map(|(id, look)| for_copies(&ids, id, look)));
            // The slot that clips a group is in it, so both have the same number of copies.
            self.type_clips.extend(sub.type_clips.drain().flat_map(|(group, slot)| {
                let copies = |id: &NodeId| ids.get(id).cloned().unwrap_or_default();
                copies(&group).into_iter().zip(copies(&slot))
            }));
            self.remap_slots_and_styles(&ids, &mut sub);
        }
        // Fills and the tables look the pattern up by its name in the file; the document has it by
        // the name it shows.
        let tile = FLIP.transform_rect_bbox(tile);
        // A graph's design draws what reaches past the tile too. The import fills the type of the
        // pattern's art, not that of a graph's copies of it, so art with type, in its opacity masks
        // too, is no design.
        if !art.iter().any(|n| holds_text_slot(n, 0) || masks_with_text_slot(n, 0) || holds_text_object(n, 0)) {
            self.design_art.insert(head.name.clone(), (art.clone(), tile));
        }
        let art = self.cut_to_tile(art, tile);
        let mut def = PatternDef::new(&self.global_names.define(Global::Pattern, &head.name), art);
        def.tile = tile;
        if self.pattern_tiles.insert(head.name.clone(), def.tile).is_some() {
            self.doc.patterns.retain(|p| p.name != def.name);
        }
        if v7 {
            self.v7_patterns.insert(head.name);
        } else {
            self.v7_patterns.remove(&head.name);
        }
        self.pattern_looks.insert(def.name.clone(), sub.drawn_looks);
        // Noted at the end of the reading, when no later definition has replaced this one.
        note_loss(&mut self.pattern_appearance_left_out, &def.name, sub.warnings.iter().any(|w| w == APPEARANCE_LEFT_OUT));
        note_loss(&mut self.pattern_styles_past_limit, &def.name, sub.styles_past_limit());
        self.doc.patterns.push(def);
        self.mesh_link_bytes = sub.mesh_link_bytes;
        self.style_room = sub.style_room;
        self.rgb_rasters.extend(sub.rgb_rasters);
        for (key, blob) in sub.doc.images {
            self.doc.images.entry(key).or_insert(blob);
        }
        self.spots.extend(sub.spots);
        self.mesh_spots.extend(sub.mesh_spots);
        self.stop_spots.extend(sub.stop_spots);
        self.cmyk_colors += sub.cmyk_colors;
        self.rgb_colors += sub.rgb_colors;
        self.mixed_inks |= sub.mixed_inks;
        for w in sub.warnings.iter().filter(|w| *w != APPEARANCE_LEFT_OUT && *w != STYLES_PAST_LIMIT) {
            self.warn(w);
        }
        true
    }

    /// [`cut_to_tile`] within the object limit: past it, the art stays intact without the tile clip,
    /// with a warning.
    fn cut_to_tile(&mut self, art: Vec<Arc<Node>>, tile: Rect) -> Vec<Arc<Node>> {
        if self.nodes > self.node_room.most - 2 && !within_tile(&self.doc, &art, tile) {
            self.refused_nodes = self.refused_nodes.min(self.nodes.saturating_add(2).saturating_sub(self.design_objects));
            self.warn(TILE_NOT_CLIPPED);
            return art;
        }
        let (art, cut) = cut_to_tile(&mut self.doc, art, tile);
        match cut {
            Ok(added) => self.nodes += added,
            Err(note) => self.warn(note),
        }
        art
    }

    /// A symbol's definition (`section`: what follows `%AI14_BeginSymbol`), read by a reader of its
    /// own into a symbol of the document, its art in the symbol's space (y down), named as the file
    /// names it unless another symbol has that name. A definition inside another one or inside a
    /// pattern's isn't read, nor is one after the first layer (the symbols were checked there, see
    /// [`Reader::check_symbols`]). Type in its art is kept as empty text slots, which the import
    /// fills from the file's text document. One it can't read whole (an operator it doesn't know,
    /// unbalanced groups, art it leaves out) isn't kept: its instances come in as the page draws
    /// them, within its art's box when that can be measured.
    fn define_symbol(&mut self, section: &[u8]) {
        self.define_symbol_from(section, SymbolHead::default());
    }

    /// [`Self::define_symbol`] for a definition whose art is written in art space
    /// ([`SymbolHead::art_space`]). Without a template box to place the art by, it isn't kept.
    fn define_symbol_in_art_space(&mut self, section: &[u8]) {
        if self.canvas_origin().is_some() {
            self.define_symbol_from(section, SymbolHead { art_space: true, ..Default::default() });
        }
    }

    /// [`Self::define_symbol`], its reader starting from `head`.
    fn define_symbol_from(&mut self, section: &[u8], head: SymbolHead) {
        if self.symbol.is_some() || self.pattern.is_some() || self.symbols_checked || self.subreader_depth >= MAX_SUBREADERS {
            return;
        }
        if self.doc.symbols.len() + self.symbol_bounds.len() >= MAX_SYMBOLS {
            self.warn(DEFINITIONS_LEFT_OUT);
            return;
        }
        let name = match Lexer::new(section).next_token().map(|t| t.tok) {
            Some(Tok::Str(bytes)) => self.names.bytes(&bytes),
            _ => return,
        };
        let mut sub = Reader::new(section);
        sub.names = self.names.part();
        sub.set_color_model(self.color_model);
        sub.subreader_depth = self.subreader_depth + 1;
        sub.symbol = Some(head);
        sub.template = self.template;
        // The gradients, art styles and patterns defined so far and the names given, lent.
        sub.gradients = std::mem::take(&mut self.gradients);
        sub.global_names = std::mem::take(&mut self.global_names);
        sub.styles = std::mem::take(&mut self.styles);
        sub.arrowheads = std::mem::take(&mut self.arrowheads);
        sub.pattern_tiles = std::mem::take(&mut self.pattern_tiles);
        sub.v7_patterns.clone_from(&self.v7_patterns);
        sub.nodes = self.nodes;
        self.lend_budgets(&mut sub);
        let read = sub.open(Kind::Group, false).and_then(|()| sub.run());
        self.take_back_budgets(&mut sub);
        self.take_back_objects(&sub, &read);
        self.gradients = std::mem::take(&mut sub.gradients);
        self.global_names = std::mem::take(&mut sub.global_names);
        self.styles = std::mem::take(&mut sub.styles);
        self.arrowheads = std::mem::take(&mut sub.arrowheads);
        self.pattern_tiles = std::mem::take(&mut sub.pattern_tiles);
        self.names.absorb(std::mem::take(&mut sub.names));
        // Art stopped by a trailer, or with an array, type, image, placed file, gradient mesh or
        // gradient still open at the end (as [`Reader::run_string`] checks), isn't whole.
        let open = sub.done
            || sub.stack.iter().any(|v| matches!(v, V::Mark))
            || !sub.marks.is_empty()
            || sub.text.is_some()
            || sub.raster.is_some()
            || sub.place.is_some()
            || sub.mesh.is_some()
            || sub.gradient_def.is_some();
        let head = sub.symbol.take().unwrap_or_default();
        let (registration, dynamic) = (head.registration, head.dynamic);
        let measured = read.is_ok() && !open && sub.unsupported.is_empty() && sub.unknown.is_empty() && sub.frames.len() == 1;
        let Some(frame) = sub.frames.pop().filter(|_| measured) else { return };
        // Of type written twice, the copy on `%_` lines goes, as it does on the layers.
        let mut kids: Vec<Arc<Node>> = frame.children.into_iter().map(Arc::new).collect();
        // No blend in a symbol waits for its type.
        drop_commented_copies(&mut kids, &sub.hidden_ids, &Default::default(), std::iter::empty());
        sub.keep_symbol_frames(&kids, head.pattern_space);
        let mut kids: Vec<Node> = kids.into_iter().map(Arc::unwrap_or_clone).collect();
        // Unmarked foreign symbols do not declare the coordinate convention of their patterns.
        // Our writer explicitly declares symbol-art space, so those definitions can retain paint. The
        // patterns of placed PDFs are placed in the symbol's space as their art is.
        // Only the import of a file's layers fills the text slots of a symbol's type: a reader of the
        // definitions alone (a file read as its PDF part, a symbol library) leaves such a symbol out.
        // The import also leaves out symbols whose type clips its group or is in an opacity mask,
        // where it doesn't fill the slots, and symbols with type that a look draws for no text
        // object of its own (a group's look, say), whose story isn't known.
        let whole = !head.left_out
            && !kids.iter().any(|n| holds_look_slot(n, 0))
            && !(self.defs_only && kids.iter().any(|n| holds_text_slot(n, 0)))
            && sub.type_clips.is_empty()
            && !kids.iter().any(|n| masks_with_text_slot(n, 0))
            && !sub.images_incomplete
            && sub.unread.is_empty()
            && sub.hidden_unread.is_empty()
            && (head.pattern_space || !kids.iter().any(|n| paints_pattern(n, self.placed_parts.as_ref(), 0)))
            // The steps a blend becomes at the scale the file declares are the symbol's art too.
            && !kids.iter().any(|kid| {
                sub.drawn_steps.at_scale(kid, self.declared_symbol_scale()).is_some_and(|n| {
                    (holds_text_slot(&n, 0) && !holds_text_slot(kid, 0))
                        || masks_with_text_slot(&n, 0)
                        || (!head.pattern_space && paints_pattern(&n, self.placed_parts.as_ref(), 0))
                })
            });
        if !whole {
            let boxes = self.doc.symbol_boxes();
            let bounds = kids.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.visual_bounds_with(&boxes)));
            drop(boxes);
            if let Some(b) = bounds.filter(|b| sane(*b) && b.area() > 0.0) {
                self.symbol_bounds.insert(name, b);
            }
            return;
        }
        // A dictionary between two objects is the first one's, not the symbol's.
        let variant = head.variant.filter(|_| kids.len() == 1);
        let art = match (kids.len(), kids.pop()) {
            (1, Some(one)) => one,
            // An id of the art's own reader, as the ids of `head.parts` are.
            (_, last) => Node::group(sub.doc.alloc_id(), kids.into_iter().chain(last).map(Arc::new).collect()),
        };
        // The group a definition holds its art in, when it holds one object, isn't linked to a
        // graphic style and isn't a part that a dynamic symbol's instances may change.
        let linked = sub.style_links.iter().any(|(id, _)| *id == art.id) || (dynamic && head.parts.iter().any(|(id, _)| *id == art.id));
        let art = match symbol_art_member(&art).filter(|_| !linked).cloned() {
            Some(m) => Arc::unwrap_or_clone(m),
            None => art,
        };
        let read_art = art;
        let art = self.copy_from(&read_art, &sub.foreign_groups, &sub.alpha_masked);
        self.remap_symbol_ids(&read_art, &art, &mut sub, head.pattern_space);
        let named = self.unique_symbol_name(if name.is_empty() { "Symbol" } else { &name });
        self.keep_symbol_parts(&named, &read_art, head.parts, &sub.looks_beside);
        self.doc.symbols.push(Symbol { name: named.clone(), art: Arc::new(art), dynamic });
        self.mesh_link_bytes = sub.mesh_link_bytes;
        self.style_room = sub.style_room;
        if let Some(reg) = registration.and_then(symbol_registration) {
            self.doc.set_symbol_registration(&named, reg);
        }
        if head.graphic {
            self.doc.set_symbol_export_type(&named, SymbolExportType::Graphic);
        }
        if let Some(grid) = head.guides {
            self.symbol_guides.push((named.clone(), grid));
        }
        self.symbol_variants.extend(variant.map(|v| (named.clone(), v)));
        if sub.warnings.iter().any(|w| w == crate::import::ai::blend::DRAWN) {
            self.symbol_blends_drawn.insert(named.clone());
        }
        if self.defs_only && sub.warnings.iter().any(|w| w == APPEARANCE_LEFT_OUT) {
            self.symbol_appearance_left_out.insert(named.clone());
        }
        note_loss(&mut self.symbol_styles_past_limit, &named, sub.styles_past_limit());
        self.symbol_names.entry(name).or_insert_with(|| named.clone());
        self.rgb_rasters.extend(sub.rgb_rasters);
        for (key, blob) in sub.doc.images {
            self.doc.images.entry(key).or_insert(blob);
        }
        self.spots.extend(sub.spots);
        self.mesh_spots.extend(sub.mesh_spots);
        self.stop_spots.extend(sub.stop_spots);
        self.cmyk_colors += sub.cmyk_colors;
        self.rgb_colors += sub.rgb_colors;
        self.mixed_inks |= sub.mixed_inks;
        self.drawn_looks += sub.drawn_looks;
        self.symbol_notes.push((named, sub.warnings));
    }

    /// Adds the notes on the art of the symbols that are kept, once the symbols read are checked
    /// ([`Self::check_symbols`]). Those on the art of symbols that went are dropped.
    pub(super) fn note_kept_symbols(&mut self) {
        let notes = std::mem::take(&mut self.symbol_notes);
        let kept: HashSet<String> = self.doc.symbols.iter().map(|s| s.name.clone()).collect();
        for note in notes.iter().filter(|(named, _)| kept.contains(named)).flat_map(|(_, notes)| notes) {
            self.warn(note);
        }
    }

    /// How many times as large the symbols' art is by the scale the file declares, which isn't always
    /// the one its page is at.
    pub(super) fn declared_symbol_scale(&self) -> f64 {
        if self.symbols_own_size { 1.0 } else { self.canvas_scale }
    }

    /// Takes out the symbols read whose art holds a blend that becomes steps a symbol's art can't have at
    /// the scale the file declares ([`Self::define_symbol`]), when the file gives that scale after their
    /// definitions. Their art's boxes are kept, as of the other symbols left out.
    pub(super) fn leave_out_barred(&mut self) {
        if self.barred_steps.is_empty() {
            return;
        }
        let boxes = self.doc.symbol_boxes();
        let left: HashMap<String, Option<Rect>> = (self.doc.symbols.iter())
            .filter(|s| self.becomes_barred(&s.art))
            .map(|s| (s.name.clone(), s.art.visual_bounds_with(&boxes).filter(|b| sane(*b) && b.area() > 0.0)))
            .collect();
        drop(boxes);
        self.doc.symbols.retain(|s| !left.contains_key(&s.name));
        for named in left.keys() {
            self.doc.set_symbol_registration(named, SymbolRegistration::CENTER);
            self.doc.clear_symbol_export_type(named);
        }
        let gone = self.symbol_names.extract_if(|_, named| left.contains_key(named));
        self.symbol_bounds.extend(gone.filter_map(|(file, named)| Some((file, (*left.get(&named)?)?))));
    }

    /// Does a blend in `art`, a symbol's, become steps that a symbol's art can't have at the scale the file declares?
    fn becomes_barred(&self, art: &Node) -> bool {
        if self.barred_steps.is_empty() {
            return false;
        }
        let declared = self.declared_symbol_scale();
        // A blend in the steps of another one may be the one with such steps.
        let drawn = self.drawn_steps.at_scale(art, declared);
        self.barred_steps.at_scale(drawn.as_deref().unwrap_or(art), declared).is_some()
    }

    /// Does a symbol read hold a blend that becomes such steps ([`Self::becomes_barred`])?
    pub(super) fn has_barred_symbol(&self) -> bool {
        self.doc.symbols.iter().any(|s| self.becomes_barred(&s.art))
    }

    /// Does a symbol read hold type while the symbols' art is to be drawn at a scale
    /// ([`Self::symbol_scale`]) that `to_doc`, art space → the document, doesn't have?
    pub(super) fn scales_symbol_type_alone(&self, to_doc: Affine) -> bool {
        let [layers, ..] = to_doc.as_coeffs();
        self.symbol_scale().is_some_and(|s| s != layers) && self.doc.symbols.iter().any(|s| holds_text_slot(&s.art, 0))
    }

    /// Keeps a symbol's text slot names and frames, the frames' paint, its type that lost its look, the
    /// drawn steps of its live blends and its graphic style links under their ids in the document. Drawn
    /// steps that a symbol's art couldn't have ([`Self::define_symbol`]: a text slot, or a pattern without
    /// `pattern_space`) are kept apart, for [`Self::becomes_barred`] alone.
    fn remap_symbol_ids(&mut self, read_art: &Node, art: &Node, sub: &mut Reader<'_>, pattern_space: bool) {
        if sub.style_links.is_empty()
            && sub.slot_names.is_empty()
            && sub.slot_frames.is_empty()
            && sub.type_left_plain.is_empty()
            && sub.symbol_frames.is_empty()
            && sub.drawn_steps.is_empty()
        {
            return;
        }
        let mut ids = HashMap::new();
        pair_ids(read_art, art, &mut ids, 0);
        for (blend, steps) in std::mem::take(&mut sub.drawn_steps).into_last_read_first() {
            let super::super::blend::DrawnGroup { children: steps, promoted_wrap } = steps;
            let Some(blends) = ids.get(&blend).cloned() else { continue };
            let typed = steps.iter().any(|n| holds_text_slot(n, 0));
            let placed = self.placed_parts.as_ref();
            let barred = steps.iter().any(|n| masks_with_text_slot(n, 0) || (!pattern_space && paints_pattern(n, placed, 0)));
            if barred || typed {
                // Type in the steps alone bars them, not beside type of the art.
                if barred || !holds_text_slot(art, 0) {
                    for blend in blends {
                        let copies = steps.iter().map(|step| Arc::new(self.doc.reid(step))).collect();
                        self.barred_steps.insert(blend, copies, promoted_wrap);
                    }
                }
                continue;
            }
            // Each copy of the blend has steps of its own.
            for blend in blends {
                let copies = steps
                    .iter()
                    .map(|step| {
                        let copy = self.copy_from(step, &sub.foreign_groups, &sub.alpha_masked);
                        pair_ids(step, &copy, &mut ids, 0);
                        Arc::new(copy)
                    })
                    .collect();
                self.drawn_steps.insert(blend, copies, promoted_wrap);
            }
        }
        // A symbol with type in its opacity masks is left out ([`Self::define_symbol`]), so a slot has
        // one place in the art.
        let slot = |id: &NodeId| ids.get(id).and_then(|copies| copies.first()).copied();
        // Type that isn't in the art any more doesn't come in, nor does a slot beside it that isn't.
        self.type_left_plain
            .extend(sub.type_left_plain.drain().filter_map(|(id, beside)| Some((slot(&id)?, beside.iter().filter_map(slot).collect()))));
        self.symbol_frames.extend(sub.symbol_frames.drain().filter_map(|(id, text)| Some((slot(&id)?, text))));
        self.remap_slots_and_styles(&ids, sub);
    }

    /// Keeps the text slot names and frames and the graphic style links of the definition `sub` read
    /// under the ids of each copy of its art in the document (`ids`, [`pair_ids`]).
    fn remap_slots_and_styles(&mut self, ids: &HashMap<NodeId, Vec<NodeId>>, sub: &mut Reader<'_>) {
        self.slot_names.extend(sub.slot_names.drain().flat_map(|(id, name)| for_copies(ids, id, name)));
        self.slot_frames.extend(sub.slot_frames.drain().flat_map(|(id, path)| for_copies(ids, id, path)));
        self.link_copies(ids, std::mem::take(&mut sub.style_links));
    }

    /// Keeps the graphic style links `links` of art read apart for each of its copies in the document
    /// (`ids`: [`pair_ids`]).
    fn link_copies(&mut self, ids: &HashMap<NodeId, Vec<NodeId>>, links: Vec<(NodeId, String)>) {
        let room = self.node_room.most.saturating_sub(self.style_links.len());
        let copies = links.iter().flat_map(|(id, style)| ids.get(id).into_iter().flatten().map(move |copy| (*copy, style.clone())));
        self.style_links.extend(copies.take(room));
    }

    /// `base`, or the first free "`base` N" (N from 2) when a symbol read has that name, as
    /// [`vectorcraft_doc::Document::unique_symbol_name`] names it, without looking at every symbol
    /// for each N.
    fn unique_symbol_name(&mut self, base: &str) -> String {
        let mut named = base.to_string();
        if self.symbol_taken.contains(&named) {
            let next = self.symbol_suffix.entry(named.clone()).or_insert(2);
            while self.symbol_taken.contains(&format!("{base} {next}")) {
                *next += 1;
            }
            named = format!("{base} {next}");
            *next += 1;
        }
        self.symbol_taken.insert(named.clone());
        named
    }

    /// Give the art of the opacity masks in `n` (a copy of a symbol's, a pattern's or a brush's art, or of a clipping path, with ids of this
    /// document, [`vectorcraft_doc::Document::reid`], which leaves masks as they are) ids of this
    /// document too.
    pub(super) fn reid_masks(&mut self, n: &mut Node, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
            let mut art = self.doc.reid(&m.art);
            self.reid_masks(&mut art, depth + 1);
            m.art = Arc::new(art);
        }
        for c in n.children_mut().into_iter().flatten() {
            self.reid_masks(Arc::make_mut(c), depth + 1);
        }
    }

    /// A copy of `read`, art of this document, with ids of its own, those of the art of its opacity masks
    /// included ([`Self::copy_from`]). The symbol instances in it have the fills for type of those in `read`
    /// ([`Reader::type_fills`]).
    pub(super) fn copy_of(&mut self, read: &Node) -> Node {
        let foreign = std::mem::take(&mut self.foreign_groups);
        let alpha_masked = std::mem::take(&mut self.alpha_masked);
        let copy = self.copy_from(read, &foreign, &alpha_masked);
        let copied = std::mem::replace(&mut self.foreign_groups, foreign);
        self.foreign_groups.extend(copied);
        let copied = std::mem::replace(&mut self.alpha_masked, alpha_masked);
        self.alpha_masked.extend(copied);
        if !self.type_fills.is_empty() {
            let mut ids = HashMap::new();
            pair_ids(read, &copy, &mut ids, 0);
            for (id, copies) in ids {
                let Some(filled) = self.type_fills.get(&id).cloned() else { continue };
                self.type_fills.extend(copies.into_iter().map(|copy| (copy, filled.clone())));
            }
        }
        copy
    }

    /// A copy of `read`, art of the reader that has the groups of non-native art `foreign` by their ids and
    /// the images `alpha_masked`, with ids of this document, those of the art of its opacity masks included.
    /// Those groups and images in it are known by those ids here too ([`Reader::foreign_groups`],
    /// [`Reader::alpha_masked`]).
    fn copy_from(&mut self, read: &Node, foreign: &HashMap<NodeId, Foreign>, alpha_masked: &HashSet<NodeId>) -> Node {
        let mut copy = self.doc.reid(read);
        self.reid_masks(&mut copy, 0);
        if !foreign.is_empty() || !alpha_masked.is_empty() {
            let mut ids = HashMap::new();
            pair_ids(read, &copy, &mut ids, 0);
            for (id, copies) in ids {
                if alpha_masked.contains(&id) {
                    self.alpha_masked.extend(copies.iter().copied());
                }
                if let Some(art) = foreign.get(&id) {
                    self.foreign_groups.extend(copies.into_iter().map(|id| (id, art.clone())));
                }
            }
        }
        copy
    }

    /// The symbol list (`section`: what follows `%AI24_BeginSymbolList`): the symbols' names in the
    /// Symbols panel's order. The first list is kept.
    fn symbol_list(&mut self, section: &[u8]) {
        if self.symbol.is_some() || self.pattern.is_some() || self.symbol_list.is_some() {
            return;
        }
        let mut lex = Lexer::new(section);
        let mut names = vec![];
        while let Some(t) = lex.next_token() {
            if let Tok::Str(bytes) = t.tok {
                if names.len() >= MAX_LISTED {
                    break;
                }
                names.push(self.names.quiet(&bytes));
            }
        }
        self.symbol_list = Some(names);
    }

    /// A plug-in object (`section`: what follows `%AI8_BeginPluginObject`): the brush manager's
    /// order or a brush ([`brush`]); other objects are left alone. A brush without a name is counted
    /// as not read.
    fn plugin_object(&mut self, section: &[u8]) {
        let Some((kind, name, params)) = brush::plugin_strings(section, &self.names) else { return };
        if kind == brush::MANAGER {
            if name.is_some() {
                self.brush_objects = true;
                self.brush_order = brush::parse_brush_manager(&params);
            }
            return;
        }
        let Some(tool) = brush::tool(&kind) else { return };
        self.brush_objects = true;
        let Some(name) = name else {
            self.brushes_unread += 1;
            return;
        };
        if self.brush_drafts.len() >= brush::MAX_BRUSHES {
            self.brushes_unread += 1;
            return;
        }
        match brush::parse_tool_object(tool, &self.names.quiet(&name), &params) {
            Ok(d) => {
                // Only the name of a brush that is read gets a note.
                self.names.bytes(&name);
                self.brush_drafts.push(d);
            }
            Err(_) => self.brushes_unread += 1,
        }
    }

    /// A brush's art (`section`: what follows `%AI8_BeginBrushPattern`, its name as a string, then
    /// the art), read by a reader of its own as a pattern's is, in a space with y down. A brush
    /// needs its art to be read whole. Meshes that lose swatch links at the limit keep their point
    /// colors and still count as whole. The art's colors count as the page's once a kept brush uses it
    /// ([`Reader::count_brush_art_colors`]): each name's first definition in the art, at most
    /// [`brush::MAX_BRUSH_ART_COLORS`] names. Art defined again replaces the art, except in
    /// brushes that a path has opened with ([`Reader::set_brush_art_aside`]).
    fn define_brush_art(&mut self, section: &[u8]) {
        if self.subreader_depth >= MAX_SUBREADERS {
            return;
        }
        if self.brush_art_sections >= brush::MAX_BRUSH_ART {
            self.warn(DEFINITIONS_LEFT_OUT);
            return;
        }
        self.brush_art_sections += 1;
        let mut lex = Lexer::new(section);
        let Some(Tok::Str(name) | Tok::Hex(name)) = lex.next_token().map(|t| t.tok) else { return };
        let name = self.names.bytes(&name);
        let mut sub = Reader::new(lex.slice(lex.offset(), section.len()));
        sub.names = self.names.part();
        sub.set_color_model(self.color_model);
        // In a space of its own (y down), with no head to take.
        sub.pattern = Some(PatternHead { taken: true, ..PatternHead::default() });
        sub.in_brush_art = true;
        sub.subreader_depth = self.subreader_depth + 1;
        // The gradients, art styles and patterns defined so far, and which patterns are in the
        // version 7 form, lent.
        sub.gradients = std::mem::take(&mut self.gradients);
        sub.styles = std::mem::take(&mut self.styles);
        sub.arrowheads = std::mem::take(&mut self.arrowheads);
        sub.pattern_tiles = std::mem::take(&mut self.pattern_tiles);
        sub.v7_patterns = std::mem::take(&mut self.v7_patterns);
        sub.global_names = std::mem::take(&mut self.global_names);
        sub.nodes = self.nodes;
        sub.template = self.template;
        let placed = self.placed_images.bytes;
        self.lend_budgets(&mut sub);
        let read = sub.open(Kind::Group, false).and_then(|()| sub.run());
        self.take_back_budgets(&mut sub);
        // Brush art with an image isn't kept.
        self.placed_images.forget_since(placed);
        self.take_back_objects(&sub, &read);
        self.gradients = std::mem::take(&mut sub.gradients);
        self.styles = std::mem::take(&mut sub.styles);
        self.arrowheads = std::mem::take(&mut sub.arrowheads);
        self.pattern_tiles = std::mem::take(&mut sub.pattern_tiles);
        self.v7_patterns = std::mem::take(&mut sub.v7_patterns);
        self.global_names = std::mem::take(&mut sub.global_names);
        self.names.absorb(std::mem::take(&mut sub.names));
        // The document's images don't count a brush's art among their users, so images are left out.
        // Brush art can lose mesh swatch links or some appearance and still be kept.
        let whole = read.is_ok()
            && sub.unsupported.is_empty()
            && sub.unknown.is_empty()
            && sub.unread.is_empty()
            && sub.hidden_unread.is_empty()
            && sub.warnings.iter().all(|w| [MESH_LINKS_LIMIT, APPEARANCE_LEFT_OUT, DEFINITIONS_LEFT_OUT, STYLES_PAST_LIMIT].contains(&w.as_str()))
            && sub.frames.len() == 1
            && sub.doc.images.is_empty();
        let Some(frame) = sub.frames.pop().filter(|f| whole && !f.children.is_empty()) else { return };
        let mut art: Vec<Arc<Node>> = frame.children.iter().map(|n| Arc::new(self.copy_from(n, &sub.foreign_groups, &sub.alpha_masked))).collect();
        let node = match art.len() {
            1 => art.pop().map(Arc::unwrap_or_clone),
            _ => Some(Node::group(self.doc.alloc_id(), art)),
        }
        .map(brush::without_frame);
        let Some(node) = node else { return };
        self.set_brush_art_aside(&name);
        self.brush_art_looks.insert(name.clone(), sub.drawn_looks);
        self.brush_art.insert(name.clone(), node);
        self.mesh_link_bytes = sub.mesh_link_bytes;
        self.style_room = sub.style_room;
        if sub.warnings.iter().any(|w| w == MESH_LINKS_LIMIT) {
            self.warn(MESH_LINKS_LIMIT);
        }
        note_loss(&mut self.brush_art_appearance_left_out, &name, sub.warnings.iter().any(|w| w == APPEARANCE_LEFT_OUT));
        note_loss(&mut self.brush_art_styles_past_limit, &name, sub.styles_past_limit());
        self.brushes_kept.art.remove(&name);
        let mut colors = BrushArtColors {
            spots: sub.spots,
            mesh_spots: sub.mesh_spots,
            stop_spots: sub.stop_spots,
            cmyk: sub.cmyk_colors,
            rgb: sub.rgb_colors,
            mixed_inks: sub.mixed_inks,
        };
        colors.keep_first(brush::MAX_BRUSH_ART_COLORS);
        self.brush_art_colors.insert(name, colors);
    }

    /// Before the brush art `name` is defined again: when a path has opened with it, the art goes
    /// under a name of its own, which the brushes with it that paths have opened with then name, so
    /// they keep the art the paths were compared with. Its other brushes get the new art.
    fn set_brush_art_aside(&mut self, name: &str) {
        if !self.brushes_kept.art.get(name).is_some_and(brush::BrushArt::taken) {
            return;
        }
        // How many sections were read makes it one no other art was put under. A brush's parameters
        // are split at slashes, so no brush in the file names it, and art of that name isn't used.
        let aside = format!("{name}/{}", self.brush_art_sections);
        fn rename<T>(map: &mut HashMap<String, T>, name: &str, to: &str) {
            if let Some(v) = map.remove(name) {
                map.insert(to.to_string(), v);
            }
        }
        rename(&mut self.brushes_kept.art, name, &aside);
        rename(&mut self.brush_art, name, &aside);
        rename(&mut self.brush_art_looks, name, &aside);
        rename(&mut self.brush_art_colors, name, &aside);
        for lost in [&mut self.brush_art_appearance_left_out, &mut self.brush_art_styles_past_limit] {
            if lost.remove(name) {
                lost.insert(aside.clone());
            }
        }
        for (draft, taken) in self.brush_drafts.iter_mut().zip(&self.brushes_kept.taken) {
            if taken.get() {
                draft.kind.rename_art(name, &aside);
            }
        }
    }

    /// Lend `sub`, a reader of a definition, what this import may still spend on laying out blends,
    /// checking envelopes, aligned dashes, outlines, Transform's copies, moved objects, brushes at a
    /// path's own settings, the colors of drawn looks, groups with drawn looks put back in them and
    /// groups whose own paint goes over live blends, envelopes or masked objects, listing the type
    /// beside type that lost its look, reading the styles of its objects (only a kept definition commits what
    /// they hold), finding the areas that compound paths with type clip to, keeping placed PDFs in symbols, cutting type into horizontal blocks, the styles of its runs, its
    /// characters, the swatch names of gradient mesh points and what geometry effects make for the comparisons with
    /// drawn looks ([`Reader::take_back_budgets`] takes back what is left; only a kept definition
    /// commits its mesh link bytes), with the scale to compare the outlines at and the patterns and spot
    /// inks kept from placed PDFs, the room for objects, whether VectorCraft wrote the file's type, and
    /// the encodings and fonts that legacy type is read with ([`super::legacy_text::TypeState::lend`]).
    /// What it reads is finished with what this reader reads.
    fn lend_budgets(&mut self, sub: &mut Reader<'_>) {
        sub.finishes = self.finishes;
        sub.node_room = self.node_room;
        sub.mesh_link_bytes = self.mesh_link_bytes;
        sub.type_state = self.type_state.lend();
        sub.type_beside = self.type_beside;
        sub.blend_budget = self.blend_budget;
        sub.live_paint.work = std::mem::take(&mut self.live_paint.work);
        sub.envelope_checks = self.envelope_checks;
        sub.envelope_spent = std::mem::take(&mut self.envelope_spent);
        sub.dash_checks = self.dash_checks;
        sub.move_checks = self.move_checks;
        sub.look_pairs = self.look_pairs;
        sub.outlines.left = self.outlines.left;
        sub.outlines.scale = if self.pattern.is_some() || self.symbol.is_some() {
            self.outlines.scale
        } else if sub.symbol.is_some() && self.symbols_own_size {
            1.0
        } else if sub.symbol.is_none() && self.defs_only && self.large_canvas.is_none() {
            // Patterns read alone keep the size they have in the file.
            1.0
        } else {
            // A pattern's tile is placed at this scale, and a brush's art is drawn by the weight of
            // its stroke, which has it too. When the reader doesn't apply the scale, the caller draws
            // the art at it where that fits the page.
            self.scale_for_definitions()
        };
        sub.copy_checks = self.copy_checks;
        sub.brush_checks = self.brush_checks;
        sub.look_comparisons = self.look_comparisons;
        sub.type_cut_work = self.type_cut_work;
        sub.style_room = self.style_room;
        (sub.member_looks.left, sub.member_looks.paint_left) = (self.member_looks.left, self.member_looks.paint_left);
        std::mem::swap(&mut sub.symbol_pdfs, &mut self.symbol_pdfs);
        self.placed_images.hold(std::mem::take(&mut self.doc.images));
        std::mem::swap(&mut sub.placed_images, &mut self.placed_images);
        std::mem::swap(&mut sub.placed_parts, &mut self.placed_parts);
        sub.straight_previews = self.previews_have_straight_alpha();
    }

    /// Take back from `sub`, which read a definition (`read`), its count of the objects read, after
    /// [`Self::take_back_budgets`]. A definition that the limit of objects stopped is noted, and so are one that is
    /// left out for a placed PDF past a limit and one in it.
    fn take_back_objects(&mut self, sub: &Reader<'_>, read: &Result<(), String>) {
        self.nodes = sub.nodes;
        let stopped = read.is_err() && self.node_room.check(self.nodes).is_err();
        if stopped || sub.definition_past_limit || sub.definitions_note().is_some() {
            self.warn(DEFINITIONS_LEFT_OUT);
        }
    }

    /// The text attribute notes present in this reader's warnings.
    pub(super) fn definition_text_notes(&self) -> impl Iterator<Item = &'static str> + '_ {
        DEFINITION_TEXT_NOTES.into_iter().filter(|note| self.warnings.iter().any(|w| w.as_str() == *note))
    }

    /// Whether objects this reader read itself, or those of the symbols kept once they are checked, didn't
    /// take their styles for a limit ([`STYLES_PAST_LIMIT`]). The patterns and brush art it defines have their own record.
    pub(super) fn styles_past_limit(&self) -> bool {
        self.warnings.iter().any(|w| w == STYLES_PAST_LIMIT)
    }

    /// The note [`DEFINITIONS_LEFT_OUT`], if definitions were left out for a limit.
    pub(super) fn definitions_note(&self) -> Option<&'static str> {
        self.warnings.iter().any(|w| w == DEFINITIONS_LEFT_OUT).then_some(DEFINITIONS_LEFT_OUT)
    }

    /// Take back from `sub` what [`Self::lend_budgets`] lent it, less what it spent, with the names of
    /// the patterns its art paints with, whether it left out a paint that waited for the color mode,
    /// which blacks it set and in which modes the definitions left out for their clipping paths can be
    /// read. Settle unclosed plug-in art before the definition takes its art.
    fn take_back_budgets(&mut self, sub: &mut Reader<'_>) {
        sub.settle_unclosed_plugins();
        self.painted_patterns.extend(std::mem::take(&mut sub.painted_patterns));
        self.node_room = sub.node_room;
        // The objects `sub` counted go on from this reader's, its designs among them.
        self.refused_nodes = self.refused_nodes.min(sub.refused_nodes.saturating_sub(self.design_objects));
        self.unset_black_dropped |= sub.unset_black_dropped;
        self.left_out_shared.merge(sub.left_out_shared);
        self.cmyk_black_set |= sub.cmyk_black_set;
        self.rgb_black_set |= sub.rgb_black_set;
        self.type_state.take_back(&mut sub.type_state);
        self.type_beside = sub.type_beside;
        self.blend_budget = sub.blend_budget;
        self.live_paint.work = std::mem::take(&mut sub.live_paint.work);
        self.envelope_checks = sub.envelope_checks;
        self.envelope_spent = std::mem::take(&mut sub.envelope_spent);
        self.dash_checks = sub.dash_checks;
        self.move_checks = sub.move_checks;
        self.look_pairs = sub.look_pairs;
        self.outlines.left = sub.outlines.left;
        self.copy_checks = sub.copy_checks;
        self.brush_checks = sub.brush_checks;
        self.look_comparisons = sub.look_comparisons;
        self.type_cut_work = sub.type_cut_work;
        self.style_room.take_reads(sub.style_room);
        (self.member_looks.left, self.member_looks.paint_left) = (sub.member_looks.left, sub.member_looks.paint_left);
        std::mem::swap(&mut sub.symbol_pdfs, &mut self.symbol_pdfs);
        std::mem::swap(&mut sub.placed_images, &mut self.placed_images);
        self.doc.images = self.placed_images.give_back();
        std::mem::swap(&mut sub.placed_parts, &mut self.placed_parts);
    }

    /// In a pattern's definition, the operands of its first operator start with its head,
    /// `(name) llx lly urx ury`: taken off them. Where the definition starts with a dictionary, the
    /// operators in it (those that paint the frame of type, say) don't have the head: it waits for the
    /// first one after.
    pub(super) fn take_head(&mut self, mut vals: Vec<V>) -> Vec<V> {
        if self.frames.len() > 1 {
            return vals;
        }
        let Some(head) = self.pattern.as_mut().filter(|h| !h.taken) else { return vals };
        head.taken = true;
        let Some((at, [x0, y0, x1, y1])) = paint::pattern_head(&vals) else { return vals };
        let Some(name) = vals.get(at).and_then(|v| self.names.paint(v, obj::ReadAs::PATTERN)) else { return vals };
        head.name = name;
        head.tile = Some(Rect::new(x0, y0, x1, y1));
        vals.split_off(at + 5)
    }
}

/// The color operators a pattern layer's colors (`@`) may hold: gray, process and custom colors,
/// and the RGB, custom and process colors that version 8 and later write.
const LAYER_COLOR_OPS: &[&[u8]] = &[b"g", b"G", b"k", b"K", b"x", b"X", b"Xa", b"XA", b"Xx", b"XX", b"Xk", b"XK"];

/// The longest string a pattern layer may have (the format's limit, 64K bytes).
const MAX_LAYER_STRING: usize = 65_535;

/// Most layers in one pattern's definition.
const MAX_LAYERS: usize = 65_536;

/// A pattern's definition in the version 7 form: its head, then a list of layers painted in order,
/// the first the lowest.
struct LegacyPattern {
    name: Vec<u8>,
    /// The tile in the pattern's space (y up).
    tile: Rect,
    layers: Vec<LegacyLayer>,
}

/// `(colors) @ (tile) &`, or `(colors) @ _ &` (no tile: the tile's box is filled with the colors' fill).
struct LegacyLayer {
    color: Vec<u8>,
    tile: Option<Vec<u8>>,
}

enum Legacy {
    /// Another form: the definition's art follows its head as operators.
    No,
    /// An unread version 7 definition, with its name.
    Malformed(Vec<u8>),
    Yes(LegacyPattern),
}

/// The next token that isn't a comment; `Err` at a pattern's definition inside this one.
fn next_operand<'s>(lex: &mut super::Lexer<'s>) -> Result<Option<super::super::lex::Token<'s>>, ()> {
    while let Some(t) = lex.next_token() {
        match t.tok {
            Tok::Comment(c) if marker(&String::from_utf8_lossy(c)) == "BeginPattern" => return Err(()),
            Tok::Comment(_) => {}
            _ => return Ok(Some(t)),
        }
    }
    Ok(None)
}

/// A pattern's definition in the version 7 form: `(name) llx lly urx ury [`, then for each layer
/// `(colors) @` and `(tile) &` or `_ &`, then `] E` (version 7 specification §3.4). It is that form
/// when a `[` that isn't on a `%_` line follows the head.
fn legacy_pattern(section: &[u8]) -> Legacy {
    let mut lex = super::Lexer::new(section);
    let mut next = || next_operand(&mut lex).ok().flatten().map(|t| (t.tok, t.hidden));
    let name = match next() {
        Some((Tok::Str(s), _)) => s,
        _ => return Legacy::No,
    };
    let mut tile = [0.0; 4];
    for v in &mut tile {
        match next() {
            Some((Tok::Num(n), _)) => *v = n,
            _ => return Legacy::No,
        }
    }
    if !matches!(next(), Some((Tok::Word(b"["), false))) {
        return Legacy::No;
    }
    let [x0, y0, x1, y1] = tile;
    let mut layers = vec![];
    let string = |t: Option<(Tok, bool)>| match t {
        Some((Tok::Str(s) | Tok::Hex(s), _)) if s.len() <= MAX_LAYER_STRING => Some(s),
        _ => None,
    };
    let word = |t: Option<(Tok, bool)>, w: &[u8]| matches!(t, Some((Tok::Word(x), _)) if x == w);
    loop {
        // Before the first layer, anything but a string or `] E` is the newer form's art (`[]0 d`).
        let first = layers.is_empty();
        let color = match next() {
            Some((Tok::Word(b"]"), _)) if !first => break,
            Some((Tok::Word(b"]"), _)) => {
                return match next() {
                    Some((Tok::Word(b"E"), _)) => Legacy::Yes(LegacyPattern { name, tile: Rect::new(x0, y0, x1, y1), layers }),
                    _ => Legacy::No,
                };
            }
            t @ Some((Tok::Str(_) | Tok::Hex(_), _)) => match string(t) {
                Some(s) => s,
                None => return Legacy::Malformed(name),
            },
            _ if first => return Legacy::No,
            _ => return Legacy::Malformed(name),
        };
        if !word(next(), b"@") {
            return Legacy::Malformed(name);
        }
        let tile = match next() {
            Some((Tok::Word(b"_"), _)) => None,
            t => match string(t) {
                Some(s) => Some(s),
                None => return Legacy::Malformed(name),
            },
        };
        if !word(next(), b"&") || layers.len() >= MAX_LAYERS {
            return Legacy::Malformed(name);
        }
        layers.push(LegacyLayer { color, tile });
    }
    // `] E` ends the definition: nothing but comments may follow it.
    if !word(next(), b"E") || !matches!(next_operand(&mut lex), Ok(None)) {
        return Legacy::Malformed(name);
    }
    Legacy::Yes(LegacyPattern { name, tile: Rect::new(x0, y0, x1, y1), layers })
}

/// How many custom colors the header may define.
pub(super) const MAX_CUSTOM_COLORS: usize = 1000;

/// The longest string the header's comments may give, in bytes.
const MAX_STRING: usize = 4096;

/// The most bytes kept of a header comment that goes on in `%%+` lines: a string of [`MAX_STRING`]
/// bytes, each written as an escape of four, and what is before it.
const MAX_OPEN: usize = 4 * MAX_STRING + 256;

/// The header comments with a string that the document uses.
#[derive(Clone, Copy)]
enum StringComment {
    /// `%%For`.
    For,
    /// `%%CMYKCustomColor`, or `%%RGBCustomColor`.
    Color { cmyk: bool },
}

/// A header comment whose string its lines so far don't end.
pub(super) struct OpenComment {
    kind: StringComment,
    /// What its lines so far hold, at most [`MAX_OPEN`] bytes.
    lines: Vec<Vec<u8>>,
    /// The length of `lines` in bytes.
    size: usize,
    /// How many parentheses are open.
    depth: usize,
}

impl OpenComment {
    /// Add `line`, what a line of the comment holds. True when no string is open after it.
    fn add(&mut self, line: Vec<u8>) -> bool {
        let ended = self.ends_in(&line);
        self.size = self.size.saturating_add(line.len());
        self.lines.push(line);
        ended
    }

    /// Count the parentheses that `v` opens and closes. True when no string is open after it.
    fn ends_in(&mut self, v: &[u8]) -> bool {
        let mut bytes = v.iter();
        while let Some(b) = bytes.next() {
            match b {
                b'\\' => {
                    bytes.next();
                }
                b'(' => self.depth += 1,
                b')' if self.depth <= 1 => return true,
                b')' => self.depth -= 1,
                _ => {}
            }
        }
        self.depth == 0
    }
}

/// What is kept of `v`, a line of a header comment: no more than shows that it is past [`MAX_OPEN`].
fn kept_line(v: &[u8]) -> Vec<u8> {
    v.get(..=MAX_OPEN).unwrap_or(v).to_vec()
}

/// Is comment `c` (without its first `%`) as long as a line that goes on in a `%%+` one?
fn is_full(c: &[u8]) -> bool {
    c.len() + 1 >= crate::ps::FULL_LINE
}

/// The PostScript string `v` starts with (after spaces), its escapes read, when it ends on the line
/// and holds at most [`MAX_STRING`] bytes.
fn ps_string(v: &[u8]) -> Option<String> {
    ps_bytes(v).map(|bytes| obj::text(&bytes))
}

/// [`ps_string`] as the string's bytes.
fn ps_bytes(v: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = v.trim_ascii_start().iter().copied().peekable();
    if bytes.next()? != b'(' {
        return None;
    }
    let (mut out, mut depth) = (Vec::new(), 0usize);
    while let Some(b) = bytes.next() {
        if out.len() > MAX_STRING {
            return None;
        }
        match b {
            b'\\' => match bytes.next()? {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'b' => out.push(8),
                b'f' => out.push(12),
                d @ b'0'..=b'7' => {
                    let mut n = u32::from(d - b'0');
                    for _ in 0..2 {
                        match bytes.peek() {
                            Some(&o @ b'0'..=b'7') => {
                                n = n * 8 + u32::from(o - b'0');
                                bytes.next();
                            }
                            _ => break,
                        }
                    }
                    out.push((n & 0xff) as u8);
                }
                other => out.push(other),
            },
            b'(' => {
                depth += 1;
                out.push(b);
            }
            b')' => {
                let Some(d) = depth.checked_sub(1) else { return Some(out) };
                depth = d;
                out.push(b);
            }
            _ => out.push(b),
        }
    }
    None
}

/// The one member of `n` when `n` is a plain group holding only it (not clipping, unnamed, shown,
/// unlocked, opaque, Normal, not isolated, knockout neutral, no knockout shape, appearance, opacity
/// mask or other extras such as object attributes): a symbol's art written as such a group
/// (definitions hold a group) is that member.
pub fn symbol_art_member(n: &Node) -> Option<&Arc<Node>> {
    let NodeKind::Group { children, clip: false } = &n.kind else { return None };
    let [one] = children.as_slice() else { return None };
    let plain = n.name.as_deref().is_none_or(str::is_empty)
        && n.visible
        && !n.locked
        && n.opacity == 1.0
        && n.blend == vectorcraft_color::BlendMode::Normal
        && !n.isolate
        && n.knockout == vectorcraft_doc::Knockout::Neutral
        && !n.knockout_shape
        && n.appearance.items.is_empty()
        && n.appearance.effects.is_empty()
        && *n.extras() == vectorcraft_doc::NodeExtras::default();
    plain.then_some(one)
}

/// Whether `n`, an object in it or the art of an opacity mask in it is filled or stroked with a
/// pattern other than those of placed PDFs in `placed`.
fn paints_pattern(n: &Node, placed: Option<&PlacedParts>, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    let pattern = |p: &super::Paint| matches!(p, super::Paint::Pattern { pattern, .. } if placed.is_none_or(|parts| !parts.has_pattern(pattern)));
    n.appearance.items.iter().any(|item| match item {
        super::AppearanceItem::Fill(f) => pattern(&f.paint),
        super::AppearanceItem::Stroke(s) => pattern(&s.paint),
    }) || n.extras().mask.as_ref().is_some_and(|m| paints_pattern(&m.art, placed, depth + 1))
        || n.children().into_iter().flatten().any(|c| paints_pattern(c, placed, depth + 1))
}

/// Does the paint of a pattern's art `art`, strokes and effects included, stay within its tile
/// `tile`? Hidden art counts as if shown, and guides are left out. A brushed stroke counts as reaching
/// as far as its brush's definition and the live effects in the brush's art say, and the least room left for
/// brush art when `doc` does not have its brush yet.
fn within_tile(doc: &Document, art: &[Arc<Node>], tile: Rect) -> bool {
    let measure = Measure { preview: true, glyphs: false };
    let tolerance = TILE_TOLERANCE.min(1e-4 * tile.width().min(tile.height()));
    let room = tile.inflate(tolerance, tolerance);
    let symbols = doc.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach);
    let (brushes, brush_effects) = (vectorcraft_brush::BrushLookup::default(), vectorcraft_effects::BrushArtBaker::default());
    art.iter()
        .filter(|n| !n.is_guide())
        .filter_map(|n| {
            let mut shown = n.without_guides().unwrap_or_else(|| (**n).clone());
            shown.visible = true;
            show_members(&mut shown);
            let brush = vectorcraft_brush::reach_within(&symbols, &shown) + brush_effects.reach(&symbols, &brushes, &shown);
            Some((bounds_in_with(&symbols, &shown, Affine::IDENTITY, measure)?, brush))
        })
        .all(|(b, o)| b.x0 - o >= room.x0 && b.y0 - o >= room.y0 && b.x1 + o <= room.x1 && b.y1 + o <= room.y1)
}

/// The art `art` of a pattern's definition as its tile `tile` (in the same space) shows it: a
/// definition's box masks its art, where the tiles of a [`PatternDef`] draw what reaches past them
/// over their neighbors. Art within the tile ([`within_tile`]) or already in one group clipped to it,
/// which paints nothing of its own past it, is left as it is; other art goes in one group clipped to
/// the tile, which would be too deep for some art: that stays intact without the tile clip. With it,
/// how many objects were added, or the warning.
pub(crate) fn cut_to_tile(doc: &mut Document, art: Vec<Arc<Node>>, tile: Rect) -> (Vec<Arc<Node>>, Result<usize, &'static str>) {
    let path = craft_geom::shapes::rectangle(tile);
    let bare = |n: &Node| n.appearance.items.is_empty() && n.appearance.effects.is_empty();
    let clips = |n: &Node| matches!(&n.kind, NodeKind::Path { path: p, clipping: true, .. } if *p == path) && bare(n);
    let cut = matches!(art.as_slice(), [one] if bare(one) && one.clipping_path().is_some_and(|c| clips(c)));
    if cut || within_tile(doc, &art, tile) {
        return (art, Ok(0));
    }
    let deepest = 1 + art.iter().map(|n| depth(n)).max().unwrap_or(0);
    if deepest > MAX_DEPTH || deepest > vectorcraft_doc::MAX_DEPTH {
        return (art, Err(DEEP_TILE_NOT_CLIPPED));
    }
    let clip = NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: true, guide: false };
    let clip = Arc::new(Node::new(doc.alloc_id(), clip));
    let children = std::iter::once(clip).chain(art).collect();
    (vec![Arc::new(Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true }))], Ok(2))
}

/// Whether `n` or an object in it is a text object's slot ([`super::document::slot_of`]).
pub(super) fn holds_text_slot(n: &Node, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    super::document::slot_of(n.name.as_deref()).is_some() || n.children().into_iter().flatten().any(|c| holds_text_slot(c, depth + 1))
}

/// Whether `n` or an object in it is the slot of type that a look draws ([`super::is_look_slot`]).
fn holds_look_slot(n: &Node, depth: usize) -> bool {
    depth > MAX_DEPTH || super::is_look_slot(n.name.as_deref()) || n.children().into_iter().flatten().any(|c| holds_look_slot(c, depth + 1))
}

/// Whether the opacity mask of `n` or of an object in it holds a text object's slot: the import
/// fills the slots of a symbol's art, not of its masks.
pub(super) fn masks_with_text_slot(n: &Node, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    n.extras().mask.as_ref().is_some_and(|m| holds_text_slot(&m.art, depth + 1) || masks_with_text_slot(&m.art, depth + 1))
        || n.children().into_iter().flatten().any(|c| masks_with_text_slot(c, depth + 1))
}

/// Whether `n`, an object in it or one in the art of their opacity masks is a text object.
fn holds_text_object(n: &Node, depth: usize) -> bool {
    depth > MAX_DEPTH
        || matches!(n.kind, NodeKind::Text(_))
        || n.extras().mask.as_ref().is_some_and(|m| holds_text_object(&m.art, depth + 1))
        || n.children().into_iter().flatten().any(|c| holds_text_object(c, depth + 1))
}

/// Each id of `old` and its descendants → the ids of the objects in its places in `new`, a copy of
/// `old` with new ids ([`vectorcraft_doc::Document::reid`]), in the order the places come. An object
/// has one place, but the art of an opacity mask that several objects share has one on each of them.
/// So an object and one inside it that isn't in its masks have the same number of places, and the
/// ids at one index are of the same copy.
pub(super) fn pair_ids(old: &Node, new: &Node, ids: &mut HashMap<NodeId, Vec<NodeId>>, depth: usize) {
    ids.entry(old.id).or_default().push(new.id);
    if depth > MAX_DEPTH {
        return;
    }
    if let (Some(a), Some(b)) = (old.extras().mask.as_ref(), new.extras().mask.as_ref()) {
        pair_ids(&a.art, &b.art, ids, depth + 1);
    }
    if let (Some(a), Some(b)) = (old.children(), new.children()) {
        for (a, b) in a.iter().zip(b) {
            pair_ids(a, b, ids, depth + 1);
        }
    }
}

/// `value`, kept for the object `id` of art read apart, for each of that object's copies in the document
/// (`ids`: [`pair_ids`]).
fn for_copies<T: Clone>(ids: &HashMap<NodeId, Vec<NodeId>>, id: NodeId, value: T) -> Vec<(NodeId, T)> {
    ids.get(&id).into_iter().flatten().map(|copy| (*copy, value.clone())).collect()
}

/// The registration point `AI13PatternRegistrationType` `v` gives a symbol: 1 to 9 from the top
/// left, row by row (5 the center); `None` for other numbers.
pub(super) fn symbol_registration(v: f64) -> Option<SymbolRegistration> {
    (v.fract() == 0.0 && (1.0..=9.0).contains(&v)).then(|| SymbolRegistration(v as u8 - 1))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::types::MAX_NODES;
    use super::*;

    /// A header string that no line ends takes [`MAX_OPEN`] bytes at most, however many lines go on
    /// with it, also when each of them opens a string of its own. The rereading of such lines is limited.
    #[test]
    fn an_open_header_string_keeps_a_limited_length() {
        let start = format!("%CMYKCustomColor: 0 1 0 0 ({}", "n".repeat(227));
        let kept = |reader: &Reader<'_>| reader.open_comment.as_ref().map(|open| (open.lines.concat().len(), open.size));
        let mut reader = Reader::new(b"");
        reader.string_comment(start.as_bytes(), None);
        let more = format!("%+ {}", "n".repeat(251));
        reader.string_comment(more.as_bytes(), None);
        let size = " 0 1 0 0 (".len() + 227 + 251;
        assert_eq!(kept(&reader), Some((size, size)), "within the limit");
        for _ in 0..100 {
            reader.string_comment(more.as_bytes(), None);
        }
        assert_eq!(kept(&reader), None, "past the limit");

        let mut reader = Reader::new(b"");
        reader.string_comment(start.as_bytes(), None);
        let opens = format!("%+ ({}", "n".repeat(250));
        for _ in 0..MAX_CUSTOM_COLORS + 200 {
            reader.string_comment(opens.as_bytes(), None);
            let (length, size) = kept(&reader).expect("a full line leaves its string open");
            assert!(length == size && size <= MAX_OPEN, "{length}, {size}");
        }
        assert!(reader.unended_strings > MAX_CUSTOM_COLORS, "{}", reader.unended_strings);
    }

    #[test]
    fn postscript_strings_read_their_escapes_and_end_on_the_line() {
        assert_eq!(ps_string(b" (Ann \\(R\\) (x) \\101\\0618) (Org)").as_deref(), Some("Ann (R) (x) A18"));
        assert_eq!(ps_string(b"(a\\nb\\\\)").as_deref(), Some("a\nb\\"));
        assert_eq!(ps_string(b"(never ends \\)"), None);
        assert_eq!(ps_string(b"(ends in a backslash\\"), None);
        assert_eq!(ps_string(b"no string"), None);
        let long = format!("({})", "x".repeat(MAX_STRING + 1));
        assert_eq!(ps_string(long.as_bytes()), None);
        let longest = format!("({})", "x".repeat(MAX_STRING));
        assert_eq!(ps_string(longest.as_bytes()).map(|s| s.len()), Some(MAX_STRING));
    }

    /// Definitions nested in a definition aren't read, however deep, and none is read past the
    /// limit of nested readers.
    #[test]
    fn deeply_nested_symbol_definitions_stop_at_subreader_limit() {
        let mut definition = String::from("(Outer) 0 A 0 Xw 0 Ae\n");
        for i in 0..300 {
            definition.push_str(&format!("%AI14_BeginSymbol\n(S{i}) 0 Ae\n"));
        }
        definition.push_str("0 0 m\n4 0 L\n4 4 L\n0 4 L\nf\n");
        for _ in 0..300 {
            definition.push_str("%AI10_EndSymbol\n0 0 m\n4 0 L\n4 4 L\n0 4 L\nf\n");
        }
        let mut reader = Reader::new(b"");
        reader.subreader_depth = MAX_SUBREADERS;
        reader.define_symbol(definition.as_bytes());
        assert!(reader.doc.symbols.is_empty());
        reader.subreader_depth = 0;
        reader.define_symbol(definition.as_bytes());
        let names: Vec<&str> = reader.doc.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Outer"]);
    }

    /// Definitions past the limit aren't read, however they are named.
    #[test]
    fn symbol_definitions_stop_at_the_limit_even_with_one_name() {
        let mut reader = Reader::new(b"");
        for _ in 0..MAX_SYMBOLS + 10 {
            reader.define_symbol(b"(Same) 0 A 0 Xw 0 Ae\nu\nU\n");
        }
        assert_eq!(reader.doc.symbols.len(), MAX_SYMBOLS);
        assert_eq!(reader.doc.symbols.last().map(|s| s.name.as_str()), Some(format!("Same {MAX_SYMBOLS}").as_str()));
        assert_eq!(reader.warnings, [DEFINITIONS_LEFT_OUT]);
    }

    /// Reads the section of a definition of one kind.
    type Define = for<'r, 's> fn(&mut Reader<'r>, &'s [u8]);

    /// Definitions that the reader has no room for are noted once: those past the limit of objects, and those
    /// past the number of patterns and of sections of brush art.
    #[test]
    fn definitions_past_a_limit_are_noted() {
        let squares = "0 g\n0 0 m\n4 0 L\n4 4 L\nf\n".repeat(5);
        let symbol = symbol_section("S", &squares);
        let pattern = format!("(P) 0 0 20 20\n0 A\n0 Xw\n0 Ae\n{squares}E\n");
        let art = format!("(B)\n{squares}");
        let mut reader = Reader::new(b"");
        for (nodes, note) in [(0, None), (MAX_NODES - 2, Some(DEFINITIONS_LEFT_OUT))] {
            reader.nodes = nodes;
            reader.define_symbol(symbol.as_bytes());
            reader.define_pattern(pattern.as_bytes());
            reader.define_brush_art(art.as_bytes());
            assert_eq!(reader.definitions_note(), note, "{nodes} objects before");
            assert_eq!((reader.doc.symbols.len(), reader.brush_art.len()), (1, 1), "{nodes} objects before");
        }
        assert_eq!(reader.warnings, [DEFINITIONS_LEFT_OUT]);
        // One reader for each kind, as the first one stopped would leave the others no room.
        let kinds: [(&str, Define, &str); 3] = [
            ("symbol", |r, s| r.define_symbol(s), &symbol),
            ("pattern", |r, s| r.define_pattern(s), &pattern),
            ("brush art", |r, s| r.define_brush_art(s), &art),
        ];
        for (what, define, section) in kinds {
            let mut reader = Reader::new(b"");
            reader.nodes = MAX_NODES - 2;
            define(&mut reader, section.as_bytes());
            assert_eq!(reader.warnings, [DEFINITIONS_LEFT_OUT], "{what}");
        }
        let mut full = Reader::new(b"");
        full.brush_art_sections = brush::MAX_BRUSH_ART - 1;
        full.define_brush_art(art.as_bytes());
        assert_eq!((full.brush_art.len(), full.definitions_note()), (1, None), "the last brush art that fits");
        full.define_brush_art(art.replace("(B)", "(C)").as_bytes());
        assert_eq!((full.brush_art.len(), full.definitions_note()), (1, Some(DEFINITIONS_LEFT_OUT)));
        let mut full = Reader::new(b"");
        full.define_pattern(pattern.as_bytes());
        let tile = *full.pattern_tiles.get("P").expect("the pattern's tile");
        full.pattern_tiles.extend((2..MAX_PATTERNS).map(|i| (format!("P{i}"), tile)));
        full.define_pattern(pattern.replace("(P)", "(Q)").as_bytes());
        assert_eq!((full.doc.patterns.len(), full.definitions_note()), (2, None), "the last pattern that fits");
        full.define_pattern(pattern.replace("(P)", "(R)").as_bytes());
        assert_eq!((full.doc.patterns.len(), full.definitions_note()), (2, Some(DEFINITIONS_LEFT_OUT)));
    }

    /// The page's art within the box of a symbol left out stands for its instances. Type can be out of
    /// its frame, so a painted frame doesn't count in that box, as type doesn't.
    #[test]
    fn the_box_of_a_symbol_left_out_is_that_of_its_art_without_text_frames() {
        let square = "0 g\n0 0 m\n0 4 L\n4 4 L\n4 0 L\n0 0 L\nf\n";
        // Its reader has no template box to place the type in, so the symbol is left out.
        let framed = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n/Art :\nX=\n0 1 1 0 1 0 0 Xa\n30 30 m\n80 30 L\n80 50 L\n30 50 L\nf\nX+\n;\n\
                      /ConfiningPath ,\n2 /TextAntialiasing ,\n;\n";
        let mut reader = Reader::new(b"");
        reader.define_symbol(symbol_section("Tag", &format!("{square}{framed}")).as_bytes());
        assert!(reader.doc.symbols.is_empty());
        // GUARDS: the box went round the square and the painted frame both.
        let size = reader.symbol_bounds.get("Tag").map(|b| (b.width().round(), b.height().round()));
        assert_eq!(size, Some((4.0, 4.0)));
        // The type alone gives no box: the instances are not read, as before their frames were.
        reader.define_symbol(symbol_section("Alone", framed).as_bytes());
        assert_eq!(reader.symbol_bounds.get("Alone"), None);
    }

    /// A pattern on a text object's frame in a symbol that doesn't say its patterns are in its own space
    /// is left out with a note, and the frame's other paint stays, as the symbol does.
    #[test]
    fn a_pattern_on_a_text_frame_in_a_symbol_needs_the_symbols_own_space() {
        use super::super::{Appearance, AppearanceItem, FillLayer, Paint};
        let fill = |paint| AppearanceItem::Fill(FillLayer::new(paint));
        let dots = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let paint = Appearance { items: vec![fill(Paint::solid(vectorcraft_color::Color::BLACK)), fill(dots)], ..Default::default() };
        let frame = Node::path(NodeId(2), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0)), paint);
        let slot = Arc::new(Node::group(NodeId(1), vec![]));
        for (own_space, items) in [(true, 2), (false, 1)] {
            let mut reader = Reader::new(b"");
            reader.painted_frames.insert(slot.id, (frame.clone(), false));
            reader.keep_symbol_frames(std::slice::from_ref(&slot), own_space);
            let kept = reader.symbol_frames.get(&slot.id).and_then(|t| t.type_path_paint.as_ref()).map(|a| a.items.len());
            // GUARDS: the pattern would paint from the wrong place, or take the whole symbol out.
            assert_eq!(kept, Some(items), "own space: {own_space}");
            assert_eq!(reader.warnings.len(), usize::from(!own_space), "{:?}", reader.warnings);
        }
    }

    /// A copy of a group of non-native art is known as one too, also in opacity mask art that two objects
    /// share, whether the art is a definition's, whose ids are its own, or this document's. The images whose
    /// alpha channel is their opacity mask are known by the ids of their copies in the same way.
    #[test]
    fn copies_of_non_native_art_are_known_by_their_new_ids() {
        let shared = Arc::new(Node::group(NodeId(1), vec![]));
        let masked = |id| {
            let mut n = Node::group(NodeId(id), vec![]);
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(&shared), true)));
            Arc::new(n)
        };
        let read = Node::group(NodeId(5), vec![Arc::new(Node::group(NodeId(2), vec![])), masked(3), masked(4)]);
        let mut reader = Reader::new(b"");
        let known = |reader: &Reader<'_>| {
            let mut ids: Vec<NodeId> = reader.foreign_groups.keys().copied().collect();
            ids.sort_unstable();
            ids
        };
        let places = |n: &Node| {
            let [own, first, second] = n.children().unwrap().as_slice() else { panic!("{n:?}") };
            let mut ids = vec![own.id, first.extras().mask.as_ref().unwrap().art.id, second.extras().mask.as_ref().unwrap().art.id];
            ids.sort_unstable();
            ids
        };
        let foreign = HashMap::from([1, 2].map(|id| (NodeId(id), Foreign::Members(None))));
        let copy = reader.copy_from(&read, &foreign, &HashSet::from([1, 2].map(NodeId)));
        assert_eq!(known(&reader), places(&copy));
        let again = reader.copy_of(&copy);
        let mut both = [places(&copy), places(&again)].concat();
        both.sort_unstable();
        assert_eq!(known(&reader), both);
        assert_eq!(reader.alpha_masked, both.into_iter().collect::<HashSet<NodeId>>());
    }

    /// A copy of a symbol instance has the fills for type that the instance has, also in opacity mask art that has no
    /// type of its own. One read as a document of its own takes none from an object here with the same id.
    #[test]
    fn copies_of_a_symbol_instance_keep_its_fills_for_type() {
        let placed = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Label".into(), xf: Affine::IDENTITY });
        let mut read = Node::group(NodeId(902), vec![Arc::new(Node::group(NodeId(903), vec![]))]);
        read.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(placed.clone(), true)));
        let mut reader = Reader::new(b"");
        let filled = HashSet::from([vec![1, 0], vec![2]]);
        reader.type_fills.insert(placed.id, filled.clone());
        let mut in_place = read.clone();
        reader.reid(&mut in_place);
        for copy in [reader.copy_of(&read), in_place] {
            let id = copy.extras().mask.as_ref().unwrap().art.id;
            assert_ne!(id, placed.id);
            assert_eq!(reader.type_fills.get(&id), Some(&filled));
        }
        assert_eq!(reader.type_fills.len(), 3);
        let mut imported = [read];
        reader.reid_imported(&mut imported);
        assert_eq!(reader.type_fills.len(), 3);
    }

    /// An object linked to a graphic style in opacity mask art that two objects of a symbol share stays
    /// linked to it in the mask of each.
    #[test]
    fn copies_of_mask_art_that_objects_share_each_keep_their_graphic_style() {
        let (mut reader, mut sub) = (Reader::new(b""), Reader::new(b""));
        let art = Arc::new(Node::group(NodeId(1), vec![]));
        let masked = |id| {
            let mut n = Node::group(NodeId(id), vec![]);
            let mask = vectorcraft_doc::OpacityMask { art: art.clone(), clip: true, invert: false, disabled: false, linked: true };
            n.extras_mut().mask = Some(Box::new(mask));
            Arc::new(n)
        };
        let read = Node::group(NodeId(4), vec![masked(2), masked(3)]);
        sub.style_links.push((art.id, "Glow".into()));
        let mut kept = reader.doc.reid(&read);
        reader.reid_masks(&mut kept, 0);
        reader.remap_symbol_ids(&read, &kept, &mut sub, false);
        let in_masks: Vec<NodeId> = kept.children().unwrap().iter().map(|c| c.extras().mask.as_ref().unwrap().art.id).collect();
        assert_ne!(in_masks[0], in_masks[1]);
        // GUARDS: only the last copy was linked.
        assert_eq!(reader.style_links, in_masks.iter().map(|id| (*id, "Glow".to_string())).collect::<Vec<_>>());
    }

    /// The registration points 1 to 9 run from the top left, row by row; other numbers give none.
    #[test]
    fn symbol_registration_numbers_run_row_by_row() {
        assert_eq!(symbol_registration(1.0), Some(SymbolRegistration(0)));
        assert_eq!(symbol_registration(5.0), Some(SymbolRegistration::CENTER));
        assert_eq!(symbol_registration(9.0), Some(SymbolRegistration(8)));
        for v in [0.0, 10.0, 2.5, -1.0, f64::NAN] {
            assert_eq!(symbol_registration(v), None);
        }
    }

    #[test]
    fn brush_art_stops_at_subreader_limit() {
        let art = b"(A)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n";
        let mut reader = Reader::new(b"");
        reader.define_brush_art(art);
        assert_eq!(reader.brush_art.len(), 1);
        let mut reader = Reader::new(b"");
        reader.subreader_depth = MAX_SUBREADERS;
        reader.define_brush_art(art);
        assert!(reader.brush_art.is_empty());
    }

    #[test]
    fn brush_art_sections_stop_at_their_limit_with_repeated_names() {
        let mut reader = Reader::new(b"");
        reader.brush_art_sections = brush::MAX_BRUSH_ART - 1;
        reader.define_brush_art(b"(A)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n");
        let first = reader.brush_art.get("A").map(|n| n.id);
        assert!(first.is_some());
        // The same name again is past the limit: the first art stays.
        reader.define_brush_art(b"(A)\n0 g\n0 0 m\n8 0 L\n8 8 L\nf\n");
        assert_eq!(reader.brush_art.get("A").map(|n| n.id), first);
    }

    /// An Art brush named `name` at the defaults with the art section `art`.
    fn plain_art_brush(name: &str, art: &str) -> brush::BrushDraft {
        let brush = vectorcraft_brush::ArtBrush::default();
        let kind = brush::DraftKind::Art { brush, art: art.to_string(), settings: None, color_read: true };
        brush::BrushDraft { name: name.to_string(), kind, all_read: true }
    }

    #[test]
    fn brushes_sharing_art_stop_at_the_budget_of_copied_nodes() {
        let mut reader = Reader::new(b"");
        reader.define_brush_art(b"(A)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n");
        let nodes = reader.brush_art.get("A").map(brush::art_weight).unwrap_or_default();
        assert!(nodes > 0);
        let draft = |i: usize| plain_art_brush(&format!("Brush {i}"), "A");
        let drafts: Vec<_> = (0..5).map(draft).collect();
        let (kept, left_out) = brush::finish_brushes_within(drafts.clone(), &[], &reader.brush_art, None, 3 * nodes);
        assert_eq!((kept.len(), left_out), (3, 2));
        let (kept, left_out) = brush::finish_brushes_within(drafts, &[], &reader.brush_art, None, 5 * nodes);
        assert_eq!((kept.len(), left_out), (5, 0));
        // A second brush of the same name is left out without using the budget.
        let mut repeated: Vec<_> = (0..2).map(draft).collect();
        repeated.insert(1, draft(0));
        assert_eq!(brush::kept_brushes(&repeated, &[], &reader.brush_art, 2 * nodes), [true, false, true]);
        let (kept, left_out) = brush::finish_brushes_within(repeated, &[], &reader.brush_art, None, 2 * nodes);
        assert_eq!((kept.len(), left_out), (2, 1));
    }

    /// A brush that an object opened with keeps its room in the budget when the art of a brush before it
    /// is defined again with more points.
    #[test]
    fn a_taken_brush_keeps_its_room_in_the_budget_of_copied_nodes() {
        let mut reader = Reader::new(b"");
        reader.define_brush_art(b"(A)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n");
        reader.define_brush_art(b"(B)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n");
        let weight = |reader: &Reader<'_>, name: &str| reader.brush_art.get(name).map(brush::art_weight).unwrap_or_default();
        let budget = 2 * weight(&reader, "A");
        let draft = |name: &str| plain_art_brush(name, name);
        let drafts = vec![draft("A"), draft("B")];
        let taken = [false, true].map(std::cell::Cell::new);
        assert_eq!(brush::kept_brushes(&drafts, &taken, &reader.brush_art, budget), [true, true]);
        reader.define_brush_art(b"(A)\n0 g\n0 0 m\n4 0 L\n4 2 L\n4 4 L\nf\n");
        assert!(weight(&reader, "A") > weight(&reader, "B") && weight(&reader, "A") <= budget);
        assert_eq!(brush::kept_brushes(&drafts, &[], &reader.brush_art, budget), [true, false]);
        assert_eq!(brush::kept_brushes(&drafts, &taken, &reader.brush_art, budget), [false, true]);
        let (kept, left_out) = brush::finish_brushes_within(drafts, &taken, &reader.brush_art, None, budget);
        assert_eq!((kept.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), left_out), (vec!["B"], 1));
    }

    /// A Pattern brush holds a copy of its art for each tile, the corner tile's twice, and all of them
    /// count. One that doesn't fit is left out without using the budget.
    #[test]
    fn a_pattern_brush_counts_every_tiles_copy_against_the_budget() {
        let mut reader = Reader::new(b"");
        reader.define_brush_art(b"(A)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n");
        let nodes = reader.brush_art.get("A").map(brush::art_weight).unwrap_or_default();
        assert!(nodes > 0);
        let draft = |name: &str, slots: [bool; 5]| brush::BrushDraft {
            name: name.to_string(),
            kind: brush::DraftKind::Pattern {
                tiles: slots.map(|named| named.then(|| "A".to_string())),
                scale: 100.0,
                colorization: vectorcraft_brush::Colorization::None,
            },
            all_read: true,
        };
        for (slots, copies) in [
            ([true, false, false, false, false], 1),
            ([true, true, true, false, false], 3),
            ([true, false, false, true, false], 2),
            ([true, false, false, false, true], 2),
            ([true; 5], 5),
        ] {
            let drafts = [draft("Rail", slots)];
            assert_eq!(brush::kept_brushes(&drafts, &[], &reader.brush_art, copies * nodes), [true], "{slots:?}");
            assert_eq!(brush::kept_brushes(&drafts, &[], &reader.brush_art, copies * nodes - 1), [false], "{slots:?}");
        }
        let drafts = [draft("Rail", [true; 5]), draft("Plain", [true, false, false, false, false])];
        assert_eq!(brush::kept_brushes(&drafts, &[], &reader.brush_art, 4 * nodes), [false, true]);
        // An Art brush after a Pattern brush takes its name and its share of the budget first.
        let ribbon = |name: &str| plain_art_brush(name, "A");
        assert_eq!(brush::kept_brushes(&[draft("Rail", [true; 5]), ribbon("Ribbon")], &[], &reader.brush_art, 5 * nodes), [false, true]);
        assert_eq!(brush::kept_brushes(&[draft("Rail", [true; 5]), ribbon("Rail")], &[], &reader.brush_art, 6 * nodes), [false, true]);
    }

    #[test]
    fn brush_art_with_an_unread_object_is_not_kept() {
        // A placed file the data keeps no preview of, shown and hidden.
        let placed =
            "%AI5_BeginPlace\n%%FileType: 1\n[5 0 0 -5 0 200] 10 20 14 22 4 4 0\n(missing.png)`\n%%IncludeFile:missing.png\n~\n%AI5_EndPlace\n";
        let hidden: String = placed.lines().map(|l| format!("%_{l}\n")).collect();
        for placed in [placed, hidden.as_str()] {
            let art = format!("(A)\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{placed}");
            let mut reader = Reader::new(b"");
            reader.define_brush_art(art.as_bytes());
            assert!(reader.brush_art.is_empty(), "{placed:?}");
        }
    }

    /// A blend of two keys along a straight spine, with its drawn steps and its record.
    fn blend() -> String {
        use crate::import::ai::tests::{blend_file, blend_record};
        blend_file("%_10 50 m\n%_110 50 L\n", [Some("A"), Some("B")], &blend_record(&['A', 'B']))
    }

    /// A symbol's definition named `name` whose art is `art`.
    fn symbol_section(name: &str, art: &str) -> String {
        format!("({name})\n0 A\n0 Xw\n0 Ae\nu\n{art}U\n")
    }

    /// The art style `Bent`: a Zig Zag of 3 pt with one ridge in each segment and corner points, over
    /// a blue fill.
    fn zig_zag_style() -> String {
        let keys = "3 /Real (amount) ,\n1 /Real (absoluteness) ,\n1 /Real (ridges) ,\n0 /Real (roundness) ,\n";
        crate::import::ai::tests::distort_styles("Adobe Zigzag", keys, Some("0 0 0 0 0 0 1 Xa\n"))
    }

    /// Whether `n` or an object in it has a Zig Zag.
    fn zig_zags(n: &Node) -> bool {
        n.appearance.effects.iter().any(|e| e.id == "distort.zigZag") || n.children().is_some_and(|c| c.iter().any(|k| zig_zags(k)))
    }

    /// Whether `n` or an object in it is a live blend.
    fn holds_blend(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Blend { .. }) || n.children().is_some_and(|c| c.iter().any(|k| holds_blend(k)))
    }

    /// Blends in symbols' definitions lay out their objects from the import's one budget: once a
    /// definition has spent it, the next definition's blend keeps its drawn steps.
    #[test]
    fn blends_in_symbol_definitions_spend_the_imports_budget() {
        let mut reader = Reader::new(b"");
        reader.define_symbol(symbol_section("One", &blend()).as_bytes());
        let one = super::super::types::BLEND_BUDGET - reader.blend_budget;
        assert!(one > 0, "the definition's blend spends from the reader's budget");
        let mut reader = Reader::new(b"");
        reader.blend_budget = one;
        reader.define_symbol(symbol_section("One", &blend()).as_bytes());
        reader.define_symbol(symbol_section("Two", &blend()).as_bytes());
        assert_eq!(reader.blend_budget, 0);
        let live: Vec<bool> = reader.doc.symbols.iter().map(|s| holds_blend(&s.art)).collect();
        assert_eq!(live, [true, false]);
    }

    /// Placed PDFs in symbols' definitions share their reader's limits on their objects and on the
    /// bytes of their images. The symbol whose PDF goes past what is left isn't kept, nor is one
    /// with a PDF after it, while a symbol without one still is. That symbols are left out is noted,
    /// except by a reader that reads no PDFs in symbols.
    #[test]
    fn placed_pdfs_in_symbol_definitions_share_the_imports_limits() {
        use crate::import::ai::read::art::{MIN_SYMBOL_PDF_OBJECTS, SymbolPdfs};
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        let squares = "0 0 1 rg 1 2 4 3 re f 1 0 0 rg 1 5 4 3 re f";
        let image = "q 4 0 0 6 1 2 cm BI /W 2 /H 1 /BPC 8 /CS /RGB /F /AHx ID FF000000FF00> EI Q";
        for (content, objects, bytes) in [(squares, MIN_SYMBOL_PDF_OBJECTS, usize::MAX), (image, usize::MAX, 1)] {
            let section = |name: &str| symbol_section(name, &placed_pdf(&tiny_pdf(10.0, content), -8104.0, 8257.0));
            let mut reader = Reader::new(b"");
            reader.template = Some([100.5, 50.5, 100.5, 50.5]);
            reader.define_symbol(section("Default limits").as_bytes());
            assert_eq!(reader.doc.symbols.len(), 1, "{content}");
            // The document has an image once, whichever symbols show it, so it counts once.
            let left = reader.symbol_pdfs.bytes;
            reader.define_symbol(section("Again").as_bytes());
            assert_eq!(reader.doc.symbols.len(), 2, "{content}");
            assert_eq!(reader.symbol_pdfs.bytes, left, "{content}");

            // Room for one PDF of squares, and for less than the image. A PDF left out that way, one that there is no
            // room to start and one where there is no room at all are each noted on their own.
            reader.symbol_pdfs = SymbolPdfs::default();
            reader.symbol_pdfs.objects = objects;
            reader.symbol_pdfs.bytes = bytes;
            for name in ["One", "Two", "Three"] {
                let symbols = reader.doc.symbols.len();
                reader.warnings.clear();
                reader.define_symbol(section(name).as_bytes());
                let left_out = reader.doc.symbols.len() == symbols;
                assert_eq!(reader.definitions_note(), left_out.then_some(DEFINITIONS_LEFT_OUT), "{content}: {name}");
            }
            reader.symbol_pdfs.objects = MIN_SYMBOL_PDF_OBJECTS - 1;
            reader.warnings.clear();
            reader.define_symbol(section("Less than one").as_bytes());
            assert_eq!(reader.warnings, [DEFINITIONS_LEFT_OUT], "{content}");
            reader.define_symbol(symbol_section("Plain", "0 g\n0 0 m\n4 0 L\n4 4 L\nf\n").as_bytes());
            let names: Vec<&str> = reader.doc.symbols.iter().map(|s| s.name.as_str()).collect();
            let kept: &[&str] = if content == squares { &["One", "Plain"] } else { &["Plain"] };
            assert_eq!(names[2..], *kept);
            assert!(!reader.symbol_pdfs.has_room());
            let mut reader = Reader::new(b"");
            reader.template = Some([100.5, 50.5, 100.5, 50.5]);
            reader.symbol_pdfs = SymbolPdfs::none();
            reader.define_symbol(section("Not used").as_bytes());
            assert_eq!((reader.doc.symbols.len(), reader.definitions_note()), (0, None), "{content}");
        }
    }

    /// A placed PDF outside symbols whose images there is no memory for is left out with a warning. Its
    /// images count in the reader of the whole file, also when a pattern's definition holds it.
    #[test]
    fn a_placed_pdf_without_memory_for_its_images_is_left_out() {
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
        let pdf = tiny_pdf(10.0, "q 4 0 0 6 1 2 cm BI /W 2 /H 1 /BPC 8 /CS /RGB /F /AHx ID FF000000FF00> EI Q");
        let section = format!("(P) 0 0 20 20\n0 A\n0 Xw\n0 Ae\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{}E\n", placed_pdf(&pdf, 0.0, 30.0));
        for kept in [true, false] {
            let mut reader = Reader::new(b"");
            if !kept {
                reader.placed_images.free_of_checks = 0;
            }
            with_free(Some(SPARE_MEMORY - 1), None, || reader.define_pattern(section.as_bytes()));
            let warned = reader.warnings.iter().any(|w| w.starts_with(super::super::types::NON_NATIVE_ART_UNREAD));
            assert_eq!(warned, !kept, "{:?}", reader.warnings);
            assert_eq!(reader.placed_images.bytes > 0, kept);
        }
    }

    /// A placed PDF in a pattern whose image a symbol already keeps needs no more memory and is kept. One with
    /// another image is left out.
    #[test]
    fn a_placed_pdf_in_a_pattern_reuses_the_image_of_a_symbol() {
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
        let pdf = |samples: &str| tiny_pdf(10.0, &format!("q 4 0 0 6 1 2 cm BI /W 2 /H 1 /BPC 8 /CS /RGB /F /AHx ID {samples}> EI Q"));
        let (first, second) = (pdf("FF000000FF00"), pdf("0000FFFF0000"));
        let mut reader = Reader::new(b"");
        reader.placed_images.free_of_checks = 0;
        reader.template = Some([100.5, 50.5, 100.5, 50.5]);
        reader.define_symbol(symbol_section("Mark", &placed_pdf(&first, -8104.0, 8257.0)).as_bytes());
        reader.template = None;
        assert_eq!((reader.doc.symbols.len(), reader.doc.images.len(), reader.placed_images.bytes), (1, 1, 0));
        for (name, pdf, without) in [("Same", &first, false), ("Other", &second, true)] {
            let art = format!("0 A\n0 Xw\n0 Ae\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{}", placed_pdf(pdf, 0.0, 30.0));
            let section = format!("({name}) 0 0 20 20\n{art}E\n");
            with_free(Some(SPARE_MEMORY - 1), None, || reader.define_pattern(section.as_bytes()));
            let left_out = reader.warnings.iter().any(|w| w.starts_with(super::super::types::NON_NATIVE_ART_UNREAD));
            assert_eq!(left_out, without, "{name}: {:?}", reader.warnings);
            assert_eq!((reader.doc.images.len(), reader.placed_images.bytes), (1, 0), "{name}");
        }
    }

    /// The images of the placed PDFs in a pattern or in brush art that isn't kept do not count, and those
    /// of a pattern kept before it still do.
    #[test]
    fn the_images_of_definitions_that_are_not_kept_do_not_count() {
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        let art = |samples: &str| {
            let content = format!("q 4 0 0 6 1 2 cm BI /W 2 /H 1 /BPC 8 /CS /RGB /F /AHx ID {samples}> EI Q");
            format!("0 A\n0 Xw\n0 Ae\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{}", placed_pdf(&tiny_pdf(10.0, &content), 0.0, 30.0))
        };
        let (first, second) = (art("FF000000FF00"), art("0000FFFF0000"));
        let mut reader = Reader::new(b"");
        // An open group after the art leaves a definition incomplete.
        reader.define_pattern(format!("(Open) 0 0 20 20\n{first}u\n").as_bytes());
        assert_eq!((reader.doc.patterns.len(), reader.placed_images.bytes), (0, 0), "a pattern");
        reader.define_brush_art(format!("(Art)\n{first}").as_bytes());
        assert_eq!((reader.brush_art.len(), reader.placed_images.bytes), (0, 0), "brush art");
        reader.define_pattern(format!("(Kept) 0 0 20 20\n{first}E\n").as_bytes());
        let counted = reader.placed_images.bytes;
        assert!(counted > 0, "the pattern kept has an image");
        reader.define_pattern(format!("(Open) 0 0 20 20\n{second}u\n").as_bytes());
        assert_eq!((reader.doc.patterns.len(), reader.placed_images.bytes), (1, counted), "after a pattern kept");
        // The image kept is still known.
        reader.define_pattern(format!("(Again) 0 0 20 20\n{first}E\n").as_bytes());
        assert_eq!((reader.doc.patterns.len(), reader.placed_images.bytes), (2, counted), "the same image again");
    }

    /// A reader opens 64 placed PDFs in symbols at most, also when they draw nothing: a PDF that
    /// draws is kept as the 64th and left out as the 65th.
    #[test]
    fn placed_pdfs_that_draw_nothing_count_towards_the_imports_limit() {
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        let section = |name: &str, content: &str| symbol_section(name, &placed_pdf(&tiny_pdf(10.0, content), -8104.0, 8257.0));
        let square = "1 0 0 rg 1 2 4 6 re f";
        let mut reader = Reader::new(b"");
        reader.template = Some([100.5, 50.5, 100.5, 50.5]);
        // An empty page, and one whose art its clip hides.
        for i in 0..63 {
            let content = if i % 2 == 0 { "q Q" } else { "q 8 8 1 1 re W n 1 0 0 rg 1 2 4 3 re f Q" };
            reader.define_symbol(section(&format!("Nothing {i}"), content).as_bytes());
            assert!(reader.symbol_pdfs.has_room(), "{i}");
        }
        reader.define_symbol(section("Last", square).as_bytes());
        assert!(!reader.symbol_pdfs.has_room());
        reader.define_symbol(section("Past", square).as_bytes());
        let kept = |name: &str| reader.doc.symbols.iter().any(|s| s.name == name);
        assert!(kept("Last"));
        assert!(!kept("Past"));
    }

    /// A placed PDF with more objects than the reader has room for is left out, and what follows it
    /// still reads. The symbol or the brush art that holds it is left out with it, which is noted.
    #[test]
    fn a_placed_pdf_past_the_objects_limit_is_left_out_alone() {
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        let squares: String = (0..5).map(|i| format!("0.{i} 0 1 rg 1 {} 4 1 re f ", 2 + i)).collect();
        let large = placed_pdf(&tiny_pdf(10.0, &squares), -8104.0, 8257.0);
        let plain = "0 g\n0 0 m\n4 0 L\n4 4 L\nf\n";
        for (nodes, kept, note) in [(0, &["Large", "Plain"][..], None), (MAX_NODES - 5, &["Plain"][..], Some(DEFINITIONS_LEFT_OUT))] {
            let mut reader = Reader::new(b"");
            reader.template = Some([100.5, 50.5, 100.5, 50.5]);
            reader.nodes = nodes;
            reader.define_symbol(symbol_section("Large", &large).as_bytes());
            assert_eq!(reader.definitions_note(), note, "{nodes}");
            reader.define_symbol(symbol_section("Plain", plain).as_bytes());
            let names: Vec<&str> = reader.doc.symbols.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, kept, "{nodes}");
            let mut reader = Reader::new(b"");
            reader.nodes = nodes;
            reader.define_brush_art(format!("(Large)\n{large}").as_bytes());
            assert_eq!(reader.definitions_note(), note, "{nodes}, brush art");
            reader.define_brush_art(format!("(Plain)\n{plain}").as_bytes());
            let mut names: Vec<&str> = reader.brush_art.keys().map(String::as_str).collect();
            names.sort_unstable();
            assert_eq!(names, kept, "{nodes}, brush art");
        }
    }

    /// A symbol and brush art with a placed PDF that has a pattern past the most that are kept are left out, which is
    /// noted. A pattern is kept without what that pattern paints, with the warning on the placed PDF.
    #[test]
    fn definitions_with_a_pattern_of_a_placed_pdf_past_the_most_are_noted() {
        use crate::import::ai::tests::{patterned_pdf, placed_pdf, tiling_pattern};
        let pdf = patterned_pdf(&[&tiling_pattern(1, "", "0 0 1 rg 0 0 1 1 re f")], "", "/Pattern cs /P0 scn 1 2 4 6 re f");
        let art = format!("0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{}", placed_pdf(&pdf, 0.0, 30.0));
        let pattern = format!("(P) 0 0 20 20\n0 A\n0 Xw\n0 Ae\n{art}E\n");
        let kinds: [(&str, Define, &str, bool); 3] = [
            ("symbol", |r, s| r.define_symbol(s), &symbol_section("S", &placed_pdf(&pdf, -8104.0, 8257.0)), true),
            ("brush art", |r, s| r.define_brush_art(s), &format!("(B)\n{art}"), true),
            ("pattern", |r, s| r.define_pattern(s), &pattern, false),
        ];
        let tile = |i: usize| {
            let mut def = PatternDef::new(&format!("P{i}"), vec![]);
            def.tile = Rect::new(0.0, 0.0, i as f64, 1.0);
            def
        };
        for (what, define, section, left_out) in kinds {
            for (before, past) in [(MAX_PATTERNS - 1, false), (MAX_PATTERNS, true)] {
                let mut reader = Reader::new(b"");
                reader.template = Some([100.5, 50.5, 100.5, 50.5]);
                let mut full = Document::new(10.0, 10.0);
                full.patterns = (1..=before).map(tile).collect();
                let mut parts = PlacedParts::default();
                let brought = parts.read(&full, &None, &mut reader.global_names);
                parts.keep(brought);
                reader.placed_parts = Some(parts);
                define(&mut reader, section.as_bytes());
                let kept = reader.doc.symbols.len() + reader.brush_art.len() + reader.doc.patterns.len();
                let lost = past && left_out;
                assert_eq!((kept, reader.definitions_note()), (usize::from(!lost), lost.then_some(DEFINITIONS_LEFT_OUT)), "{what}, {before}");
                let warned = reader.warnings.iter().any(|w| w.starts_with("patterns in placed PDFs are left out"));
                assert_eq!(warned, past && !left_out, "{what}, {before}: {:?}", reader.warnings);
            }
        }
    }

    /// The objects of the data are limited for each chunk of it, for the readers of its definitions too, and
    /// the error names the memory when that runs out.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn the_objects_limit_holds_for_each_chunk_of_the_data() {
        use crate::import::ai::read::art::MIN_SYMBOL_PDF_OBJECTS;
        use vectorcraft_doc::source::{with_art_chunk, with_free};
        let refused = Err(format!("it has more than {MAX_NODES} objects"));
        for (chunk, free, chunks, counted) in [
            (1 << 20, Some(1 << 40), 1, refused.clone()),
            (10, None, 1, refused),
            (10, Some(1 << 40), 3, Ok(())),
            (10, Some(0), 3, Err("there is not enough memory to read it".to_string())),
        ] {
            with_free(free, None, || {
                with_art_chunk(chunk, || {
                    let mut reader = Reader::new(b"twenty one bytes here");
                    assert_eq!(reader.symbol_pdfs.objects, chunks * 64 * MIN_SYMBOL_PDF_OBJECTS);
                    let mut sub = Reader::new(b"");
                    reader.lend_budgets(&mut sub);
                    assert_eq!(sub.count_copies(MAX_NODES + 1), counted, "chunks of {chunk} bytes, {free:?} bytes free");
                });
            });
        }
    }

    /// The spot ink of a placed PDF past the objects limit isn't kept, so it takes no place from the
    /// inks of the PDFs after it.
    #[test]
    fn a_placed_pdf_past_the_objects_limit_keeps_no_ink() {
        use crate::import::ai::tests::{harbor, patterned_pdf, placed_pdf};
        let pdf = patterned_pdf(&[], &harbor("0 1 0 0"), &"/CS0 cs 1 scn 1 2 4 6 re f ".repeat(5));
        let section = symbol_section("Large", &placed_pdf(&pdf, -8104.0, 8257.0));
        for (nodes, kept) in [(0, true), (MAX_NODES - 5, false)] {
            let mut reader = Reader::new(b"");
            reader.template = Some([100.5, 50.5, 100.5, 50.5]);
            reader.nodes = nodes;
            reader.define_symbol(section.as_bytes());
            assert_eq!(reader.doc.symbols.len(), usize::from(kept), "{nodes}");
            assert_eq!(reader.placed_parts.as_ref().map(PlacedParts::is_empty), Some(!kept), "{nodes}");
        }
    }

    /// A pattern whose placed PDF is left out isn't kept in a file with page art, as its tile would
    /// draw without it: a PDF there is no room for, one that needs a password, and one that draws
    /// only a level line or a dot (a line of no length with round caps), which have no box to fit.
    /// Without page art it is kept, and either way a warning says what is left out. The same pattern
    /// with a PDF that is read, or that draws nothing, is kept.
    #[test]
    fn a_pattern_whose_placed_pdf_is_left_out_isnt_kept() {
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        let squares: String = (0..5).map(|i| format!("0.{i} 0 1 rg 1 {} 4 1 re f ", 2 + i)).collect();
        let locked = pdf(&[PdfPage::new(10.0, 10.0, &squares)], Some("pw"));
        let squares = tiny_pdf(10.0, &squares);
        let line = tiny_pdf(10.0, "1 0 0 RG 1 4 m 5 4 l S");
        let dot = tiny_pdf(10.0, "1 0 0 RG 1 J 2 w 3 4 m 3 4 l S");
        for (what, pdf, nodes, left_out) in [
            ("read", &squares, 0, false),
            ("nothing drawn", &tiny_pdf(10.0, "q Q"), 0, false),
            ("a dot", &dot, 0, true),
            ("no room", &squares, MAX_NODES - 5, true),
            ("a password", &locked, 0, true),
            ("a level line", &line, 0, true),
        ] {
            for page_art in [true, false] {
                let mut reader = Reader::new(b"");
                reader.nodes = nodes;
                reader.page_art = page_art;
                let art = format!("0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{}", placed_pdf(pdf, 0.0, 30.0));
                reader.define_pattern(format!("(P) 0 0 20 20\n0 A\n0 Xw\n0 Ae\n{art}E\n").as_bytes());
                let kept = reader.doc.patterns.iter().any(|p| p.name == "P");
                assert_eq!(kept, !(left_out && page_art), "{what}, page art: {page_art}");
                let warned = reader.warnings.iter().any(|w| w.starts_with(super::super::types::NON_NATIVE_ART_UNREAD));
                assert_eq!(warned, left_out, "{what}, page art: {page_art}: {:?}", reader.warnings);
            }
        }
    }

    /// A placed PDF in a symbol counts as at least the smallest share of the limit when its read
    /// fails, before its page is drawn or after, and when it has pages past the one that counts. So
    /// does one whose data can't be decoded. One without a place takes nothing, as it isn't decoded.
    #[test]
    fn placed_pdfs_that_fail_to_read_count_towards_the_imports_limit() {
        use crate::import::ai::read::art::MIN_SYMBOL_PDF_OBJECTS;
        use crate::import::ai::tests::{placed_pdf, tiny_pdf};
        use vectorcraft_pdf::PdfError;
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        let square = "1 0 0 rg 1 2 4 6 re f";
        // Text only, over an editor's private data: the notice of a file saved without its art.
        let notice = PdfPage {
            resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
            entries: "/PieceInfo << /Editor << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into(),
            ..PdfPage::new(10.0, 10.0, "BT /F1 3 Tf 1 3 Td (Hi) Tj ET")
        };
        let page = || PdfPage::new(10.0, 10.0, square);
        let (cut, notice, locked) = (tiny_pdf(10.0, "0 0 1 rg 1 2 4 3 re f (unfinished"), pdf(&[notice], None), pdf(&[page()], Some("pw")));
        let error = |pdf: &[u8]| vectorcraft_pdf::import_with_report(pdf, &vectorcraft_pdf::ImportOptions::default()).err();
        assert!(matches!(error(&cut), Some(PdfError::Parse(_))));
        assert_eq!(error(&notice), Some(PdfError::PlaceholderOnly));
        assert_eq!(error(&locked), Some(PdfError::NeedsPassword));

        let mut reader = Reader::new(b"");
        reader.template = Some([100.5, 50.5, 100.5, 50.5]);
        for (name, pdf) in [("Cut", cut), ("Notice", notice), ("Locked", locked), ("Pages", pdf(&[page(), page()], None))] {
            let left = reader.symbol_pdfs.objects;
            reader.define_symbol(symbol_section(name, &placed_pdf(&pdf, -8104.0, 8257.0)).as_bytes());
            assert_eq!(left - reader.symbol_pdfs.objects, MIN_SYMBOL_PDF_OBJECTS, "{name}");
        }
        let art = placed_pdf(&tiny_pdf(10.0, square), -8104.0, 8257.0);
        for (name, part, other, takes) in
            [("Garbled", "/Data ,\n%", "/Data ,\n%vvvvv", MIN_SYMBOL_PDF_OBJECTS), ("No box", "/Bounds ,", "/Unused ,", 0)]
        {
            assert!(art.contains(part), "{name}");
            let left = reader.symbol_pdfs.objects;
            reader.define_symbol(symbol_section(name, &art.replace(part, other)).as_bytes());
            assert_eq!(left - reader.symbol_pdfs.objects, takes, "{name}");
        }
        assert!(reader.doc.symbols.is_empty());
    }

    /// Blends in patterns' and brushes' art spend from the same budget.
    #[test]
    fn blends_in_pattern_and_brush_art_spend_the_imports_budget() {
        let mut reader = Reader::new(b"");
        reader.define_pattern(format!("(P) 0 0 200 100\n0 A\n0 Xw\n0 Ae\n{}E\n", blend()).as_bytes());
        assert!(reader.blend_budget < super::super::types::BLEND_BUDGET, "a pattern's blend");
        let mut reader = Reader::new(b"");
        reader.define_brush_art(format!("(A)\n0 A\n{}", blend()).as_bytes());
        assert!(reader.blend_budget < super::super::types::BLEND_BUDGET, "a brush's blend");
    }

    /// A square with a drawn look and its live style.
    fn styled_square() -> (String, crate::import::ai::style::ArtStyle) {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        let square = "0 0 m\n0 9 L\n9 9 L\n9 0 L\n";
        let art = format!("u\n0 0 0 0 1 0 0 Xa\n{square}f\nU\n%_{}\n%_n\n1 (Red) XW\n", square.trim_end().replace('\n', "\n%_"));
        let red = super::super::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let style = ArtStyle { plain: true, simple: true, items: vec![StyleItem::Fill(red)], counted: 1, ..Default::default() };
        (art, style)
    }

    /// Kept definitions share the page's style budget and pass along its limit note.
    #[test]
    fn readers_of_definitions_share_the_room_for_styles() {
        let (art, style) = styled_square();
        // A definition whose last group doesn't end isn't kept.
        for (room, end, kept) in [(1, "E\n", 1), (1, "u\n", 0), (0, "E\n", 1), (0, "u\n", 0)] {
            let mut reader = Reader::new(b"");
            reader.style_room = super::super::types::StyleRoom::of(room);
            reader.styles.insert("Red".into(), style.clone());
            reader.define_pattern(format!("(P) 0 0 9 9\n0 A\n0 Xw\n0 Ae\n{art}{end}").as_bytes());
            assert_eq!((reader.doc.patterns.len(), reader.style_room.held()), (kept, kept * room), "{end:?}, room {room}");
            assert_eq!(reader.pattern_styles_past_limit.contains("P"), room == 0 && kept == 1, "{end:?}, room {room}");
            assert!(!reader.styles_past_limit(), "the pattern may still be replaced: {end:?}, room {room}");
        }
    }

    #[test]
    fn brush_art_and_symbols_keep_their_drawn_looks_past_the_style_limit() {
        let (art, style) = styled_square();
        for brush in [true, false] {
            let mut reader = Reader::new(b"");
            reader.style_room = super::super::types::StyleRoom::of(0);
            reader.styles.insert("Red".into(), style.clone());
            let kept = if brush {
                reader.define_brush_art(format!("(Art)\n0 A\n{art}").as_bytes());
                &reader.brush_art["Art"]
            } else {
                reader.define_symbol(symbol_section("Art", &art).as_bytes());
                let [symbol] = reader.doc.symbols.as_slice() else { panic!("expected one symbol") };
                symbol.art.as_ref()
            };
            let mut filled_paths = 0;
            kept.walk(&mut |node| {
                if matches!(node.kind, NodeKind::Path { .. }) && node.appearance.fill().is_some_and(|fill| !fill.paint.is_none()) {
                    filled_paths += 1;
                }
            });
            assert_eq!(filled_paths, 1, "brush: {brush}");
            assert_eq!(reader.style_room.held(), 0);
            let past_limit = if brush { &reader.brush_art_styles_past_limit } else { &reader.symbol_styles_past_limit };
            assert!(past_limit.contains("Art"), "brush: {brush}");
            assert!(!reader.styles_past_limit(), "the symbol may still go, and no brush uses the art yet: {brush}");
            reader.check_symbols();
            assert_eq!(reader.styles_past_limit(), !brush, "brush: {brush}");
        }
    }

    #[test]
    fn discarded_definitions_spend_style_reads() {
        let (art, style) = styled_square();
        let incomplete = format!("(P) 0 0 9 9\n0 A\n0 Xw\n0 Ae\n{art}u\n");
        let mut reader = Reader::new(art.as_bytes());
        reader.style_room = super::super::types::StyleRoom::of(1);
        reader.styles.insert("Red".into(), style);
        // Each discarded pattern reads one part and holds none of the reader's room.
        for _ in 0..super::super::types::STYLE_READS {
            reader.define_pattern(incomplete.as_bytes());
        }
        assert!(reader.doc.patterns.is_empty());
        assert_eq!(reader.style_room.held(), 0);
        assert!(!reader.styles_past_limit() && reader.pattern_styles_past_limit.is_empty());

        // The art is read as a definition's is, in a group of its own.
        reader.subreader_depth = 1;
        reader.open(Kind::Group, false).unwrap();
        reader.run().unwrap();
        let [look] = reader.frames.last().unwrap().children.as_slice() else { panic!("expected one look") };
        let [square] = look.children().unwrap().as_slice() else { panic!("expected the drawn square") };
        assert!(square.appearance.fill().is_some_and(|fill| !fill.paint.is_none()));
        assert_eq!(reader.style_room.held(), 0);
        assert!(reader.styles_past_limit());
    }

    /// The readers of definitions, one inside another too, take what geometry effects make for their
    /// comparisons from the import's one budget.
    #[test]
    fn readers_of_definitions_share_the_budget_for_effects() {
        use vectorcraft_effects::EffectWork;
        let mut reader = Reader::new(b"");
        reader.envelope_spent.work = EffectWork::new(100, 200);
        let mut outer = Reader::new(b"");
        reader.lend_budgets(&mut outer);
        assert!(outer.envelope_spent.work.take(EffectWork::new(30, 30)));
        let mut inner = Reader::new(b"");
        outer.lend_budgets(&mut inner);
        assert!(inner.envelope_spent.work.take(EffectWork::new(50, 50)));
        outer.take_back_budgets(&mut inner);
        reader.take_back_budgets(&mut outer);
        assert_eq!(reader.envelope_spent.work, EffectWork::new(20, 120));
        let mut next = Reader::new(b"");
        reader.lend_budgets(&mut next);
        assert!(!next.envelope_spent.work.take(EffectWork::new(21, 21)), "an anchor more than is left");
        assert!(next.envelope_spent.work.take(EffectWork::new(20, 21)));
    }

    /// The points of a file's gradient meshes, those in the art of its symbols, patterns and brushes
    /// among them, hold up to one limit of swatch names together: a mesh past it is read without links.
    #[test]
    fn meshes_in_definitions_and_on_the_page_share_the_limit_of_swatch_names() {
        use crate::import::ai::mesh::MAX_LINK_BYTES;
        use crate::import::ai::tests::mesh_in;

        let mesh = mesh_in("[0 1 0 0 /DeviceCMYK (Berry) /Process]", "0.5");
        // The name at each of the four points.
        let one = 4 * "Berry".len();
        /// How many points of the first mesh in `n` are linked.
        fn links(n: &Node) -> Option<usize> {
            match &n.kind {
                NodeKind::Mesh(m) => Some(m.points.iter().filter(|p| p.swatch.as_deref() == Some("Berry")).count()),
                _ => n.children()?.iter().find_map(|c| links(c)),
            }
        }
        let reader = |left: usize| {
            let mut reader = Reader::new(b"");
            reader.template = Some([0.0, 0.0, 100.0, 100.0]);
            reader.mesh_link_bytes = MAX_LINK_BYTES - left;
            reader
        };
        // Room for the first of two symbols' meshes, and for both.
        for (left, linked, spent) in [(2 * one - 1, [Some(4), Some(0)], one), (2 * one, [Some(4), Some(4)], 2 * one)] {
            let mut reader = reader(left);
            for name in ["One", "Two"] {
                reader.define_symbol(symbol_section(name, &mesh).as_bytes());
            }
            let read: Vec<Option<usize>> = reader.doc.symbols.iter().map(|s| links(&s.art)).collect();
            assert_eq!(read, linked, "{left} bytes left");
            assert_eq!(reader.mesh_link_bytes, MAX_LINK_BYTES - left + spent);
            // The notes on the symbols' art come once the symbols are checked.
            reader.check_symbols();
            let warned = reader.warnings.iter().any(|w| w == MESH_LINKS_LIMIT);
            assert_eq!(warned, spent == one, "{:?}", reader.warnings);
        }
        let mut over_limit = reader(0);
        over_limit.define_brush_art(format!("(Unlinked)\n0 A\n{mesh}").as_bytes());
        assert_eq!(over_limit.brush_art.get("Unlinked").and_then(links), Some(0));
        assert!(over_limit.warnings.iter().any(|w| w == MESH_LINKS_LIMIT));

        // A brush's art and a pattern spend from it too, and a mesh after them has what they left.
        let mut reader = reader(2 * one);
        reader.define_brush_art(format!("(A)\n0 A\n{mesh}").as_bytes());
        assert_eq!(reader.mesh_link_bytes, MAX_LINK_BYTES - one, "the brush's mesh");
        reader.define_pattern(format!("(P) 0 0 200 100\n0 A\n0 Xw\n0 Ae\n{mesh}E\n").as_bytes());
        assert_eq!(reader.mesh_link_bytes, MAX_LINK_BYTES, "the pattern's mesh");
        reader.define_symbol(symbol_section("Last", &mesh).as_bytes());
        assert_eq!(reader.doc.symbols.last().and_then(|s| links(&s.art)), Some(0));
    }

    #[test]
    fn discarded_definitions_leave_mesh_swatch_bytes_for_later_art() {
        use crate::import::ai::mesh::MAX_LINK_BYTES;
        use crate::import::ai::tests::mesh_in;

        let mesh = mesh_in("[0 1 0 0 /DeviceCMYK (Berry) /Process]", "0.5");
        let initial = MAX_LINK_BYTES - 4 * "Berry".len();
        let mut reader = Reader::new(b"");
        reader.template = Some([0.0, 0.0, 100.0, 100.0]);
        reader.mesh_link_bytes = initial;
        // An open group after the mesh leaves each definition incomplete.
        reader.define_brush_art(format!("(A)\n0 A\n{mesh}u\n").as_bytes());
        assert!(reader.brush_art.is_empty());
        assert_eq!(reader.mesh_link_bytes, initial, "discarded brush art");
        reader.define_pattern(format!("(P) 0 0 200 100\n0 A\n0 Xw\n0 Ae\n{mesh}u\n").as_bytes());
        assert!(reader.doc.patterns.iter().all(|p| p.name != "P"));
        assert_eq!(reader.mesh_link_bytes, initial, "discarded pattern");
        reader.define_symbol(symbol_section("Discarded", &format!("{mesh}u\n")).as_bytes());
        assert!(reader.doc.symbols.is_empty());
        assert_eq!(reader.mesh_link_bytes, initial, "discarded symbol");

        reader.define_symbol(symbol_section("Kept", &mesh).as_bytes());
        let mut linked = 0;
        reader.doc.symbols[0].art.walk(&mut |n| {
            if let NodeKind::Mesh(mesh) = &n.kind {
                linked += mesh.points.iter().filter(|p| p.swatch.as_deref() == Some("Berry")).count();
            }
        });
        assert_eq!(linked, 4);
        assert_eq!(reader.mesh_link_bytes, MAX_LINK_BYTES);
    }

    /// Transform's copies in symbols' definitions are checked within what one import may draw.
    #[test]
    fn copies_in_symbol_definitions_spend_the_imports_checks() {
        use crate::import::ai::CopyChecks;
        use crate::import::ai::tests::{copied_once, copied_once_style};
        // How many objects with a live Transform symbol `One` holds when it is read with `checks`
        // left, and what is left after it.
        let read = |checks: CopyChecks| {
            let mut reader = Reader::new(b"");
            reader.styles = crate::import::ai::style::art_styles(copied_once_style().as_bytes());
            reader.copy_checks = checks;
            reader.define_symbol(symbol_section("One", &copied_once()).as_bytes());
            let mut live = 0;
            for s in &reader.doc.symbols {
                s.art.walk(&mut |n| live += usize::from(n.appearance.effects.iter().any(|e| e.id == "distort.transform")));
            }
            (live, reader.copy_checks)
        };
        let (live, left) = read(CopyChecks::ALL);
        assert_eq!(live, 1);
        assert_ne!(left, CopyChecks::ALL, "the definition's object took a check");
        assert_eq!(read(CopyChecks::default()), (0, CopyChecks::default()), "with none left, it keeps its look");
    }

    /// Objects in symbols' definitions whose effect moves more than their outline are checked within
    /// the import's one count of checks.
    #[test]
    fn moved_objects_in_symbol_definitions_spend_the_imports_checks() {
        use crate::import::ai::tests::{moved_masked, moved_style, moved_tapered};
        // Whether symbol `One` holds a live Transform when `object`, in `styles`, is read in it with
        // `checks` left and none for dashes and centered widths, and what is left after it.
        let read_in = |(styles, object): (String, String), checks: usize| {
            let mut reader = Reader::new(b"");
            let styles = styles.replace("%AI9_BeginArtStyles\n", "").replace("%AI9_EndArtStyles\n", "");
            reader.styles = crate::import::ai::style::art_styles(styles.as_bytes());
            (reader.move_checks, reader.dash_checks) = (checks, 0);
            reader.define_symbol(symbol_section("One", &object).as_bytes());
            let mut live = false;
            for s in &reader.doc.symbols {
                s.art.walk(&mut |n| live |= n.appearance.effects.iter().any(|e| e.id == "distort.transform"));
            }
            (live, reader.move_checks)
        };
        let read = |checks: usize| read_in((moved_style(), moved_masked()), checks);
        assert_eq!(read(3), (true, 1), "one check for the group and one for its masked member");
        assert_eq!(read(1), (false, 0), "with too few left, it keeps its look");
        assert_eq!(read_in(moved_tapered(1.0), 2), (true, 1), "one check for a masked path, its centered widths included");
    }

    /// Envelopes in symbols' definitions are checked within the import's one count of checks. One whose grid
    /// can't be placed, in a file without a template box, isn't checked.
    #[test]
    fn envelopes_in_symbol_definitions_spend_the_imports_checks() {
        use crate::import::ai::tests::{drawn_box, envelope_content, envelope_of, straight_mesh, warp_keys};
        use vectorcraft_doc::live::EnvelopeKind;
        // With art space's origin at (0, 50) on the canvas, the contents (y down about it) and the grid (y up
        // about it) are both on the box 40 -30 160 30 of the definition. What the envelope draws is written
        // in the definition's own space, y down: for `drawn_box`, which writes y up, upside down.
        let center = crate::import::ate::CANVAS_CENTRE;
        let template = Some([center, 50.0 - center, center, 50.0 - center]);
        let mirrored =
            EnvelopeKind::Warp { style: "arc".into(), bend: -50.0, h: 0.0, v: 0.0, horizontal: true, version: vectorcraft_doc::live::WARP_NET };
        let on = Rect::new(40.0, 70.0, 160.0, 130.0);
        let (grid, keys) = (straight_mesh(1, 1, (120.0, 60.0)), warp_keys(1, 0.5, 0.0, 0.0, 0));
        let envelope = envelope_of(&grid, &keys, &envelope_content(), 1, &drawn_box(&mirrored, on, on));
        // How many of `checks` are left after the definitions `names`, in a file with the template box
        // `template`, and how many envelopes are live.
        let define = |checks: usize, template: Option<[f64; 4]>, names: &[&str]| {
            let mut reader = Reader::new(b"");
            (reader.template, reader.envelope_checks) = (template, checks);
            for name in names {
                reader.define_symbol(symbol_section(name, &envelope).as_bytes());
            }
            let mut live = 0;
            for symbol in &reader.doc.symbols {
                symbol.art.walk(&mut |n| live += usize::from(matches!(n.kind, NodeKind::Envelope { .. })));
            }
            (reader.envelope_checks, live)
        };
        let all = crate::import::ai::envelope::MAX_CHECKED;
        assert_eq!(define(all, template, &["One"]), (all - 1, 1));
        assert_eq!(define(1, template, &["One", "Two"]), (0, 1));
        assert_eq!(define(all, None, &["One"]), (all, 0));
    }

    /// Outlines in symbols' definitions are checked within the import's one total: with what one
    /// object needs left, the first definition's Zig Zag is live and the next one keeps its look.
    #[test]
    fn outlines_in_symbol_definitions_spend_the_imports_total() {
        use super::super::ops::OutlineWork;
        let styles = zig_zag_style();
        // A definition's art is read y down, so the ridges stand the other way than on a layer.
        let art = "0 Ae\nu\n0 0 1 0 0 0 1 Xa\n20 17 m\n40 23 L\n60 17 L\nF\nU\n%_0 Ae\n%_20 20 m\n%_60 20 L\n%_F\n1 (Bent) XW\n";
        // What a reader with `left` to spend has left after the definitions, and which are live.
        let define = |left: Option<OutlineWork>, names: &[&str]| {
            let mut reader = Reader::new(b"");
            reader.styles = crate::import::ai::style::art_styles(styles.as_bytes());
            let all = left.unwrap_or(reader.outlines.left);
            reader.outlines.left = all;
            for name in names {
                reader.define_symbol(symbol_section(name, art).as_bytes());
            }
            let live: Vec<bool> = reader.doc.symbols.iter().map(|s| zig_zags(&s.art)).collect();
            (all, reader.outlines.left, live)
        };
        let (all, left, live) = define(None, &["One"]);
        assert_eq!(live, [true]);
        let one = OutlineWork { lines: all.lines - left.lines, pairs: all.pairs - left.pairs };
        assert!(one.lines > 0 && one.pairs > 0, "{one:?}");
        let (_, left, live) = define(Some(one), &["One", "Two"]);
        assert_eq!((left, live), (OutlineWork::default(), vec![true, false]));
    }

    /// A Feather in a Large Canvas file's symbol is scaled with the symbol's art, so one past 1000 pt
    /// then keeps its drawn look. One in a pattern keeps the length it has in the file, and so does
    /// one in a symbol of data VectorCraft wrote.
    #[test]
    fn effect_lengths_in_a_large_canvas_files_definitions_are_checked_at_the_size_they_draw() {
        fn feathers(n: &Node) -> bool {
            n.appearance.effects.iter().any(|e| e.id == "stylize.feather") || n.children().is_some_and(|c| c.iter().any(|k| feathers(k)))
        }
        let name = "Adobe Fuzzy Mask"; // brand-ok: the filter's name in the files
        let art = "0 Ae\nu\n0 0 1 0 0 0 1 Xa\n20 20 m\n60 20 L\n60 50 L\nF\nU\n%_0 Ae\n%_20 20 m\n%_60 20 L\n%_60 50 L\n%_F\n1 (Bent) XW\n";
        // Whether the Feather is live in a symbol and in a pattern.
        let live = |radius: u32, own: bool| {
            let mut reader = Reader::new(b"");
            let keys = format!("{radius} /Real (Radius) ,\n");
            let styles = crate::import::ai::tests::distort_styles(name, &keys, Some("0 0 0 0 0 0 1 Xa\n"));
            reader.styles = crate::import::ai::style::art_styles(styles.as_bytes());
            (reader.canvas_scale, reader.large_canvas, reader.symbols_own_size) = (10.0, Some(10.0), own);
            reader.define_symbol(symbol_section("One", art).as_bytes());
            reader.define_pattern(format!("(P) 0 0 200 100\n0 A\n0 Xw\n0 Ae\n{art}E\n").as_bytes());
            let ([symbol], [pattern]) = (reader.doc.symbols.as_slice(), reader.doc.patterns.as_slice()) else {
                panic!("a symbol and a pattern: {:?} {:?}", reader.doc.symbols, reader.doc.patterns)
            };
            (feathers(&symbol.art), pattern.art.iter().any(|n| feathers(n)))
        };
        assert_eq!(live(90, false), (true, true), "900 pt in the document");
        assert_eq!(live(110, false), (false, true), "1100 pt in the document");
        assert_eq!(live(110, true), (true, true), "a symbol drawn at the file's size");
    }

    /// Outlines in the definitions of a Large Canvas file, which are read at the file's size, are
    /// compared at the size the document draws them: a look 0.1 pt from what its Zig Zag draws is
    /// 1 pt away in a file at 1/10 scale, so it stays, and the exact look is live there. The
    /// symbols of data VectorCraft wrote are drawn at the size they have in the file.
    #[test]
    fn outlines_in_a_large_canvas_files_definitions_are_checked_at_the_documents_scale() {
        // GUARDS: the outlines in definitions were compared at the file's size, so an object there
        // opened live with outlines up to the file's scale times the tolerance away from its look.
        let styles = zig_zag_style();
        let object = "%_0 Ae\n%_20 20 m\n%_60 20 L\n%_F\n1 (Bent) XW\n";
        // Its look drawn `off` to the right, with ridges `up` at the ends and down in the middle.
        let art = |off: f64, up: f64| {
            let (x0, x1, x2) = (20.0 + off, 40.0 + off, 60.0 + off);
            format!("0 Ae\nu\n0 0 1 0 0 0 1 Xa\n{x0} {} m\n{x1} {} L\n{x2} {} L\nF\nU\n{object}", 20.0 + up, 20.0 - up, 20.0 + up)
        };
        // Whether the Zig Zag is live in a symbol (read y down) and in a pattern (read y up), with
        // `set` done to the reader first.
        let live = |off: f64, set: &dyn Fn(&mut Reader<'_>)| {
            let mut reader = Reader::new(b"");
            reader.styles = crate::import::ai::style::art_styles(styles.as_bytes());
            set(&mut reader);
            reader.define_symbol(symbol_section("One", &art(off, -3.0)).as_bytes());
            reader.define_pattern(format!("(P) 0 0 200 100\n0 A\n0 Xw\n0 Ae\n{}E\n", art(off, 3.0)).as_bytes());
            let ([symbol], [pattern]) = (reader.doc.symbols.as_slice(), reader.doc.patterns.as_slice()) else {
                panic!("a symbol and a pattern: {:?} {:?}", reader.doc.symbols, reader.doc.patterns)
            };
            (zig_zags(&symbol.art), pattern.art.iter().any(|n| zig_zags(n)))
        };
        let large = |r: &mut Reader<'_>| (r.canvas_scale, r.large_canvas) = (10.0, Some(10.0));
        assert_eq!(live(0.1, &|_| {}), (true, true), "at the file's own size");
        assert_eq!(live(0.1, &large), (false, false), "a look 1 pt away in the document");
        assert_eq!(live(0.0, &large), (true, true), "the exact look");
        let own = |r: &mut Reader<'_>| {
            large(r);
            r.symbols_own_size = true;
        };
        assert_eq!(live(0.1, &own), (true, false), "a symbol drawn at the file's size");
        // The definitions alone, whose symbols the caller scales and whose patterns stay as read.
        let alone = |r: &mut Reader<'_>| (r.canvas_scale, r.defs_only) = (10.0, true);
        assert_eq!(live(0.1, &alone), (false, true), "definitions read alone");
        // The scale declared after the definitions, whether the reader applies it, reads the
        // definitions alone or leaves the scale to the caller.
        let after = |data: &'static str, apply: bool, alone: bool| {
            move |r: &mut Reader<'_>| {
                r.lex = Lexer::new(data.as_bytes());
                (r.large_canvas, r.defs_only) = (apply.then_some(1.0), alone);
            }
        };
        let late = "%%EndSetup\n%AI24_LargeCanvasScale: 10\n%AI5_BeginLayer\n";
        assert_eq!(live(0.1, &after(late, true, false)), (false, false), "declared after the definitions");
        assert_eq!(live(0.0, &after(late, true, false)), (true, true), "the exact look, declared after the definitions");
        assert_eq!(live(0.1, &after(late, false, true)), (false, true), "definitions read alone, declared after them");
        assert_eq!(live(0.1, &after(late, false, false)), (false, false), "a scale left to the caller");
        assert_eq!(live(0.0, &after(late, false, false)), (true, true), "the exact look, the scale left to the caller");
        let past = "%%BeginDocument: a\n%AI24_LargeCanvasScale: 1\n%AI5_BeginLayer\n%%EndDocument\n%AI24_LargeCanvasScale: 10\n%AI5_BeginLayer\n";
        assert_eq!(live(0.1, &after(past, true, false)), (false, false), "declared after an included document");
        // Not the scale in a section whose comments the reader doesn't read, which comes after the
        // file's own here. Versioned content that doesn't end is read.
        for (begin, end) in [
            ("%%BeginResource: procset a", "%%EndResource"),
            ("%%BeginProlog", "%%EndProlog"),
            ("%AI5_BeginPalette", "%AI5_EndPalette"),
            ("%AI14_BeginSymbol", "%AI14_EndSymbol"),
            ("%AI17_Alternate_Content", "%AI17_End_Versioned_Content"),
        ] {
            let inside = format!("%AI24_LargeCanvasScale: 10\n{begin}\n%AI24_LargeCanvasScale: 1\n{end}\n%AI5_BeginLayer\n");
            assert_eq!(Reader::new(inside.as_bytes()).scale_for_definitions(), 10.0, "in {begin}");
            let past = format!("{begin}\n%AI24_LargeCanvasScale: 1\n{end}\n%AI24_LargeCanvasScale: 10\n%AI5_BeginLayer\n");
            assert_eq!(Reader::new(past.as_bytes()).scale_for_definitions(), 10.0, "past {begin}");
        }
        let unended = b"%AI17_Alternate_Content\n%AI24_LargeCanvasScale: 10\n%AI5_BeginLayer\n";
        assert_eq!(Reader::new(unended).scale_for_definitions(), 10.0, "versioned content that doesn't end");
        // Not the scale of an included document, or one in the middle of a line or out of range.
        for other in [
            "%%BeginDocument: a\n%AI24_LargeCanvasScale: 10\n%%EndDocument\n",
            "%AI5_BeginLayer\n%AI24_LargeCanvasScale: 10\n",
            "% %AI24_LargeCanvasScale: 10\n",
            "%AI24_LargeCanvasScale: 1000\n",
        ] {
            assert_eq!(live(0.1, &after(other, true, false)), (true, true), "{other:?}");
        }
    }

    /// The scale declared in the header is the one definitions are compared at when a file placed in
    /// the data declares its own.
    #[test]
    fn a_placed_files_canvas_scale_is_not_the_definitions() {
        let mut reader = Reader::new(b"%%BeginDocument: a\n%AI24_LargeCanvasScale: 1\n%%EndDocument\n");
        reader.canvas_scale = 10.0;
        assert_eq!(reader.scale_for_definitions(), 10.0);
    }
}
