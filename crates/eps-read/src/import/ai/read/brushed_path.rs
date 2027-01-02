//! Brushed paths of version 8 files (not publicly documented; as in files that users own and sent
//! us): the path in a group on `%_` lines, with the fill and stroke it has under the brush; what the
//! brush drew, in a group on plain lines; the brush tool's `(name) 1 0 n XP`; `n` bytes as hex on `%`
//! lines; and the tag [`TAG`]. No drawn look (`9 () XW`) ends before the `XP`, as it does in newer
//! files, whose art styles have the brush ([`super::super::brush`]).
//!
//! The bytes are 32-bit words, low byte first, then the brush's name:
//!
//! - Calligraphic: 0x05060708; three numbers from 0 to 1 for what varies at random; the codes of how
//!   the diameter, the roundness and the angle vary and `AngleRelativeTo`, a byte each from the high
//!   one; and as 32-bit floats the diameter, the roundness and the angle, each with its variation
//!   either side after it.
//! - Art: 0x01020304; the width as a factor and `Spacing`, as 32-bit floats; `Adjustment` in the high
//!   byte of a word whose other bytes are the flips and Scale Proportionately (which is which isn't
//!   known, so a path with one of them on keeps its drawn look); and the colorization.
//! - Scatter and Pattern paths keep their drawn look: a Scatter brush's copies are placed by a random
//!   sequence that isn't known, and [`super::super::style`] reads no Pattern brush.
//!
//! The path opens with its brush under the rules for a path of a newer file
//! ([`Reader::style_marker`]). The path on `%_` lines never comes in beside what the brush drew.

use vectorcraft_doc::appearance::AppearanceItem;

use super::containers::{merge_group_attributes, remove_group};
use super::legacy_object::last_kept;
use super::ops::{remove_inherited_look_locks, show_look_members, stand_for};
use super::{Node, NodeId, NodeKind, Paint, Reader, V};
use crate::import::ai::blend::hex_bytes;
use crate::import::ai::brush::{PathBrush, Tool, calligraphic, tool, variation};
use crate::import::ai::style::{ArtStyle, ItemLook, StyleItem};

/// The tag after a brushed path. An empty value marks the art as brushed. A nonempty value is object data.
pub(super) const TAG: &str = "Adobe_Brushed_Path"; // brand-ok: the tag's name in the files
/// The most bytes read of one record.
const MAX_RECORD: usize = 4096;
/// The name the path's brush goes by while [`Reader::style_marker`] reads it as an art style.
const STYLE: &str = "brushed path of a version 8 file";
/// The note for a path that takes the place of its group when they have more tags than one object can.
pub(crate) const GROUP_TAGS: &str = "some brushed paths are in groups with more object tags than they can take on: the last ones are left out";

/// A brushed path whose `XP` was read, its record being read from the `%` lines after it.
#[derive(Debug)]
pub(super) struct PendingBrushedPath {
    /// The plug-in name of its brush tool.
    plugin: String,
    tool: Tool,
    /// The record's length in bytes, and its hex digits so far.
    pub(super) record: (usize, Vec<u8>),
    /// Whether its `XP` is on a `%_` line.
    hidden: bool,
    /// The group that ended just before its `XP`: what its brush drew.
    drawn_ended: Option<NodeId>,
}

/// The bytes of a brush's name and the brush's settings for the path, from the record `bytes` of a path
/// drawn with `tool`. `None` for a record or a brush kind that isn't read.
fn settings(tool: Tool, bytes: &[u8]) -> Option<(&[u8], PathBrush)> {
    let word = |i: usize| bytes.get(4 * i..)?.first_chunk::<4>().map(|w| u32::from_le_bytes(*w));
    // The shortest decimal that reads back as the 32-bit float, as a brush's definition writes it.
    let real = |i: usize| f32::from_bits(word(i)?).to_string().parse::<f64>().ok().filter(|v| v.is_finite());
    match tool {
        Tool::Calligraphic if word(0)? == 0x0506_0708 => {
            let [diameter, roundness, angle, relative] = word(4)?.to_be_bytes().map(f64::from);
            let codes = [angle, roundness, diameter];
            if relative != 0.0 || codes.iter().any(|code| variation(*code).is_none()) {
                return None;
            }
            let settings = calligraphic([real(9)?, real(7)?, real(5)?], [real(10)?.abs(), real(8)?.abs(), real(6)?.abs()], codes);
            Some((bytes.get(44..)?, PathBrush::Calligraphic { settings, known_variations: true }))
        }
        Tool::Art if word(0)? == 0x0102_0304 => {
            let (width, spacing) = (real(1)?, real(2)?);
            let [adjustment, 0, 0, 0] = word(3)?.to_be_bytes() else { return None };
            let color = f64::from(word(4)?);
            let brush = [color, width, spacing, f64::from(adjustment), 0.0, 0.0, 0.0, width, width, 0.0, 0.0, 0.0, 0.0, 1.0];
            Some((bytes.get(20..)?, PathBrush::Art(brush)))
        }
        _ => None,
    }
}

/// The fill and stroke of `object` as an art style whose stroke has the brush `name` at the settings
/// `brush`, widths divided by `scale` as a style's are in the file's units. `None` for an object other
/// than a path or compound path with one stroke without dashes, and at most one fill, in solid colors.
fn brushed_style(object: &Node, name: String, brush: PathBrush, scale: f64) -> Option<ArtStyle> {
    if !matches!(object.kind, NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. })
        || !object.appearance.effects.is_empty()
    {
        return None;
    }
    let mut brush = Some((name, brush));
    let mut st = ArtStyle { plain: true, simple: true, ..ArtStyle::default() };
    for item in &object.appearance.items {
        if !matches!(item.paint(), Paint::Solid { .. }) {
            return None;
        }
        st.items.push(match item {
            AppearanceItem::Fill(f) if st.items.is_empty() => StyleItem::Fill(f.paint.clone()),
            // How a brush draws a dashed path in these files isn't known.
            AppearanceItem::Stroke(s) if s.dash.as_ref().is_some_and(|d| d.is_dashed()) => return None,
            AppearanceItem::Stroke(s) => StyleItem::Stroke {
                paint: s.paint.clone(),
                width: s.width / scale,
                cap: s.cap,
                join: s.join,
                miter: s.miter_limit,
                dash: None,
                profile: None,
                align: s.align,
                gradient_mode: s.gradient_mode,
                brush: Some(brush.take()?),
                arrows: None,
                pattern: None,
            },
            AppearanceItem::Fill(_) => return None,
        });
        st.looks.push(ItemLook { overprint: item.overprint(), ..ItemLook::default() });
    }
    st.counted = st.items.len();
    brush.is_none().then_some(st)
}

impl Reader<'_> {
    /// The `XP` of the brush tool `plugin` with a record of `len` bytes, after the end of the group
    /// `drawn_ended`, ends a brushed path of a version 8 file: its record follows. Whether it does. In a
    /// newer file the drawn art is a drawn look ([`Reader::looks`]) or a part of a compound path, and the
    /// path comes after it. Only whole byte counts from 1 to [`MAX_RECORD`] are read.
    pub(super) fn begin_brushed_path(&mut self, plugin: &str, len: f64, hidden: bool, drawn_ended: Option<NodeId>) -> bool {
        let Some(tool) = tool(plugin) else { return false };
        let drawn = self.frames.last().and_then(|f| f.children.get(last_kept(&f.children, &self.legacy_left_out)?));
        if self.in_compound() || drawn.is_some_and(|n| self.looks.contains(&n.id)) {
            return false;
        }
        let len = if (1.0..=MAX_RECORD as f64).contains(&len) && len.fract() == 0.0 { len as usize } else { 0 };
        self.brushed_path = Some(PendingBrushedPath { plugin: plugin.to_string(), tool, record: (len, vec![]), hidden, drawn_ended });
        true
    }

    /// The record of a brushed path ended: the path takes the place of what its brush drew, with the brush
    /// on its stroke, or goes, and what the brush drew stays.
    pub(super) fn end_brushed_path(&mut self) {
        let Some(PendingBrushedPath { plugin, tool, record: (len, hex), hidden, drawn_ended }) = self.brushed_path.take() else { return };
        let Some((object, of_group)) = self.take_brushed_source(hidden, drawn_ended) else {
            return self.end_plugin_group(&plugin, drawn_ended);
        };
        let bytes = hex_bytes(&hex).filter(|bytes| bytes.len() == len).unwrap_or_default();
        let named = settings(tool, &bytes).and_then(|(name, brush)| Some((self.names.text(&V::Str(name.to_vec()))?, brush)));
        let style = named.and_then(|(name, brush)| brushed_style(&object, name, brush, self.space_scale())).filter(|_| {
            let mut partly_read = false;
            object.walk(&mut |n| partly_read |= self.partly_read.contains(&n.id));
            !partly_read
        });
        self.group_tags = Some((object.id, of_group));
        match style {
            Some(style) => self.brush_source(object, style, hidden),
            None => {
                self.drawn_looks += usize::from(!hidden);
                self.end_plugin_group(&plugin, drawn_ended);
                self.keep_brushed_look(&object);
            }
        }
        // The tags and the state block that follow are the brushed path's.
        self.plugin_group = self.frames.last().and_then(|f| f.children.last()).map(|n| n.id);
        self.set_after_object(true);
    }

    /// The drawn look `look` took the place of `object` and its object tags without the last `left_out` of them
    /// ([`stand_for`]). The tags of the group whose place the object took ([`Reader::group_tags`]) are now the look's
    /// last ones, as many of them as it took, and a note tells when it has no room for some.
    pub(super) fn pass_group_tags(&mut self, object: NodeId, look: NodeId, left_out: usize) {
        let Some((_, tags)) = self.group_tags.filter(|(of, _)| *of == object) else { return };
        let kept = tags.saturating_sub(left_out);
        self.group_tags = Some((look, kept));
        if kept < tags {
            self.warn(GROUP_TAGS);
        }
    }

    /// The surviving drawn group takes the source object's state and attributes.
    fn keep_brushed_look(&mut self, object: &Node) {
        let Some(look) = self.frames.last_mut().and_then(|f| f.children.last_mut()) else { return };
        show_look_members(look, &self.own_states, &self.joined_hidden);
        if object.locked && look.locked {
            remove_inherited_look_locks(look, &self.lock_origins);
        }
        self.lock_origins.replace(look.id, object);
        let left_out = stand_for(look, object);
        let look = look.id;
        self.pass_group_tags(object.id, look, left_out);
    }

    /// Take out the path on `%_` lines before what its brush drew, the last object, which is on `%_`
    /// lines too when `hidden` and is the group `drawn_ended`. A path alone in its group has the group's
    /// state, and its name and attributes where it has none. Returns also how many of its last object tags
    /// are the group's. `None`, with nothing taken out, when the last two objects aren't those.
    fn take_brushed_source(&mut self, hidden: bool, drawn_ended: Option<NodeId>) -> Option<(Node, usize)> {
        let children = &self.frames.last()?.children;
        let before = |end: usize| children.get(..end).and_then(|c| last_kept(c, &self.legacy_left_out));
        let drawn = before(children.len())?;
        let at = before(drawn)?;
        let (source, art) = (children.get(at)?, children.get(drawn)?);
        let on_hidden_lines = |n: &Node| self.hidden_ids.contains(&n.id);
        let outline =
            |n: &Node| matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Path { clipping: false, .. } | NodeKind::Compound { .. });
        let is_drawn = drawn_ended == Some(art.id) && matches!(art.kind, NodeKind::Group { clip: false, .. });
        if !is_drawn || !on_hidden_lines(source) || on_hidden_lines(art) != hidden || !outline(source) {
            return None;
        }
        let frame = self.frames.last_mut()?;
        // Text of an older format version with no art after the drawn art goes, as in `plugin_group_ended`.
        frame.children.truncate(drawn + 1);
        let mut source = remove_group(frame, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
        // One with a fill or stroke that isn't read goes, and what its brush drew stays.
        self.leave_to_drawn_art(source.id);
        show_look_members(&mut source, &self.own_states, &self.joined_hidden);
        // A group of several objects isn't a brushed path; it goes all the same.
        let NodeKind::Group { children, .. } = &source.kind else { return Some((source, 0)) };
        let [only] = children.as_slice() else { return Some((source, 0)) };
        let mut object = Node::clone(only);
        object.visible &= source.visible;
        if source.locked && !object.locked {
            self.lock_origins.replace(object.id, &source);
        }
        object.locked |= source.locked;
        object.name = object.name.take().or_else(|| source.name.clone());
        let mut of_group = 0;
        if let Some(attrs) = source.extras().attrs.as_deref() {
            of_group = merge_group_attributes(&mut object, attrs);
            if of_group < attrs.data.len() {
                self.warn(GROUP_TAGS);
            }
        }
        if self.partly_read.contains(&source.id) {
            self.partly_read.insert(object.id);
        }
        Some((object, of_group))
    }

    /// Read `object`, taken from before what its brush drew, as a newer file's object with the art style
    /// `style` after its drawn look.
    fn brush_source(&mut self, object: Node, style: ArtStyle, hidden: bool) {
        let id = object.id;
        let Some(f) = self.frames.last_mut() else { return };
        f.children.push(object);
        self.hidden_ids.insert(id);
        self.plugin_ended = None;
        self.set_after_object(true);
        let file_style = self.styles.insert(STYLE.into(), style);
        self.style_marker(&[V::Num(1.0), V::Str(STYLE.into())], hidden);
        match file_style {
            Some(st) => self.styles.insert(STYLE.into(), st),
            None => self.styles.remove(STYLE),
        };
        // The file links the path to no style.
        self.style_links.pop_if(|(linked, _)| *linked == id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record's words, then the brush's name.
    fn record(words: &[u32], name: &str) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).chain(name.bytes()).collect()
    }

    /// The codes and `AngleRelativeTo` of a Calligraphic record are bytes from the high one, and each
    /// setting has its variation after it. A record of another kind, with an unknown code or an angle
    /// relative to the path, or cut short isn't read.
    #[test]
    fn a_calligraphic_record_gives_the_paths_settings() {
        let words = |start: u32, codes: u32| {
            let values = [9.0_f32, 8.0, 11.0, 10.5, 90.0, 180.0].map(f32::to_bits);
            [&[start, 0, 0, 0, codes][..], &values].concat()
        };
        let good = record(&words(0x0506_0708, 0x0205_0600), "Nib");
        let (name, brush) = settings(Tool::Calligraphic, &good).unwrap();
        assert_eq!(name, b"Nib");
        let settings_read = calligraphic([90.0, 11.0, 9.0], [180.0, 10.5, 8.0], [6.0, 5.0, 2.0]);
        assert_eq!(brush, PathBrush::Calligraphic { settings: settings_read, known_variations: true });
        for (why, bad) in [
            ("another start", record(&words(0x0102_0304, 0x0205_0600), "Nib")),
            ("an unknown code", record(&words(0x0506_0708, 0x0905_0600), "Nib")),
            ("an angle relative to the path", record(&words(0x0506_0708, 0x0205_0601), "Nib")),
            ("no angle", good.iter().copied().take(36).collect()),
            ("nothing", vec![]),
        ] {
            assert_eq!(settings(Tool::Calligraphic, &bad), None, "{why}");
        }
        assert_eq!(settings(Tool::Scatter, &good), None, "another brush kind");
    }

    /// An Art record's width reads as the decimal its brush has. One with a flip or Scale
    /// Proportionately on, which can't be told apart, isn't read.
    #[test]
    fn an_art_record_gives_the_paths_settings() {
        let words = |switches: u32| [0x0102_0304, 0.505_f32.to_bits(), 0, 0x0100_0000 | switches, 2];
        let good = record(&words(0), "Ink");
        let (name, brush) = settings(Tool::Art, &good).unwrap();
        assert_eq!(name, b"Ink");
        assert_eq!(brush, PathBrush::Art([2.0, 0.505, 0.0, 1.0, 0.0, 0.0, 0.0, 0.505, 0.505, 0.0, 0.0, 0.0, 0.0, 1.0]));
        for switches in [1, 0x100, 0x1_0000] {
            assert_eq!(settings(Tool::Art, &record(&words(switches), "Ink")), None, "{switches:#x}");
        }
    }

    /// A record with a nonfinite setting is unreadable.
    #[test]
    fn a_record_with_a_nonfinite_setting_is_unreadable() {
        for width in [f32::NAN, f32::INFINITY] {
            let words = [0x0102_0304, width.to_bits(), 0, 0x0100_0000, 2];
            assert_eq!(settings(Tool::Art, &record(&words, "Ink")), None, "{width}");
        }
    }
}
