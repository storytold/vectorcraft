use std::borrow::Cow;

use super::compound_looks::PartLook;
use super::containers::{close, depth, drop_waiting_blends, drop_waiting_blends_in_last, look_of, with_parts};
use super::directives::masks_with_text_slot;
use super::document::{drawn_as, slot_of};
use super::legacy_object::{LEGACY_TEXT, is_legacy_text, last_kept, legacy_data_end};
use super::masks::weight_with_looks;
use super::member_looks::{MemberLooks, Moves, PutBack};
#[cfg(test)]
use super::types::MAX_NODES;
use super::types::{
    BLENDS, FLIP, Frame, GRAPH_UNENDED, IGNORED, Kind, LockOrigins, MAX_DEPTH, MAX_TAG_TEXT, MAX_TAGS, Missing, ObjectState, Place, PluginEnded,
    SetFor, URL_TAG, default_black, line_width,
};
use super::{
    Affine, Appearance, AppearanceItem, Arc, BlendMode, ColorMode, CustomArrowhead, Dash, FillLayer, FillRule, Global, Gradient, GradientDef,
    HashMap, HashSet, Instance, Knockout, LayerColor, LineCap, LineJoin, Node, NodeId, NodeKind, Paint, Reader, Rect, ShownNames, StrokeLayer, V,
    obj, paint,
};
use crate::ai_ops::keep_read_flat;
use crate::import::ai::envelope::{Shared, Spent, WeighedStroke, aligns_dashes, show_members};
use crate::import::ai::style::{PartNames, transforms_copies};
use crate::import::ai::type_places::{GradientLook, GradientPlaces, GradientRow, gradient_rows_to_place, type_gradient_places};
use craft_geom::{PathData, Vec2};
use vectorcraft_doc::{ArrowAlign, Arrowhead, Effect, StrokeGradientMode, random_transform};
use vectorcraft_effects::EffectWork;

#[cfg(test)]
thread_local! {
    /// The operand stack slots that `[` and `]` have looked at on this thread, to find the open
    /// `[` or to take an array's items: their work.
    static ARRAY_SLOTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The point-to-segment distances [`draws_look_outline`] has worked out on this thread.
    static OUTLINE_PAIRS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The flattened segments [`draws_look_outline`] has kept on this thread.
    static OUTLINE_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The room that a reader made on this thread has for looks kept aside ([`Reader::looks_room`]).
    pub(crate) static LOOKS_LIMIT: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_NODES) };
    /// The most parts of styles that the objects of a reader made on this thread hold, in place of its own
    /// limit ([`Reader::style_room`]).
    pub(crate) static STYLE_LIMIT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// [`ARRAY_SLOTS`] of this thread.
#[cfg(test)]
pub(crate) fn array_slots() -> u64 {
    ARRAY_SLOTS.get()
}

/// Operator `w` sets the stroke style or the fill rule, which a state block can have before its `Xd`.
fn sets_stroke_style(w: &str) -> bool {
    matches!(w, "J" | "j" | "w" | "M" | "d" | "XR")
}

/// The cap `J` sets with its operands `vals`.
pub(super) fn line_cap(vals: &[V]) -> LineCap {
    match vals.iter().rev().find_map(V::num).map(|v| v as i64) {
        Some(1) => LineCap::Round,
        Some(2) => LineCap::Square,
        _ => LineCap::Butt,
    }
}

/// The join `j` sets with its operands `vals`.
pub(super) fn line_join(vals: &[V]) -> LineJoin {
    match vals.iter().rev().find_map(V::num).map(|v| v as i64) {
        Some(1) => LineJoin::Round,
        Some(2) => LineJoin::Bevel,
        _ => LineJoin::Miter,
    }
}

/// The miter limit `M` sets with its operands `vals`; `None` for one under 1.
pub(super) fn miter_limit(vals: &[V]) -> Option<f64> {
    vals.iter().rev().find_map(V::num).filter(|v| v.is_finite() && *v >= 1.0).map(|v| v.min(500.0))
}

/// The dashes of `[dashes] phase d`, 64 lengths at most; `None` for a solid line.
pub(super) fn dashes(vals: &[V]) -> Option<Dash> {
    let pattern: Vec<f64> = vals.iter().rev().find_map(|v| if let V::Arr(a) = v { Some(Reader::nums(a)) } else { None })?;
    let offset = vals.iter().rev().find_map(V::num).unwrap_or(0.0);
    (!pattern.is_empty() && pattern.len() <= 64 && pattern.iter().all(|v| v.is_finite() && *v >= 0.0)).then(|| Dash {
        pattern,
        offset: if offset.is_finite() { offset } else { 0.0 },
        align_corners: false,
    })
}

/// Count `slots` that `[` or `]` looked at in [`ARRAY_SLOTS`]; nothing outside tests.
fn array_slots_looked_at(slots: usize) {
    #[cfg(test)]
    ARRAY_SLOTS.set(ARRAY_SLOTS.get().saturating_add(u64::try_from(slots).unwrap_or(u64::MAX)));
    #[cfg(not(test))]
    let _ = slots;
}

impl<'a> Reader<'a> {
    // ---- operators -------------------------------------------------------------------------

    fn end_array(&mut self) -> Result<(), String> {
        // The innermost `[` still on the stack (the stack is cut back by operators).
        let mut at = self.stack.len();
        while let Some(m) = self.marks.pop() {
            array_slots_looked_at(1);
            if matches!(self.stack.get(m), Some(V::Mark)) {
                at = m;
                break;
            }
        }
        array_slots_looked_at(self.stack.len() - at);
        let items: Vec<V> = self.stack.split_off(at).into_iter().skip(1).collect();
        self.push(V::Arr(items))
    }

    fn add_object_entry(&mut self) {
        if let Some(Frame { kind: Kind::Obj(o), base, .. }) = self.frames.last_mut() {
            obj::add_entry(o, &mut self.stack, *base);
            // Binary data in ASCII85 follows, up to its `~>`: a `/Binary` dictionary's
            // (`/ASCII85Decode ,`) or a non-native art object's (`/ForeignObject`'s
            // `/Data ,`, the PDF it keeps), in comment lines. ASCII85 has `_`, so a line
            // of it may start with `%_` and read as hidden tokens: a `(` there would open
            // a string that swallows the rest of the layer.
            let key = o.entries.last().and_then(|(k, _)| k.as_deref());
            if o.ty == LEGACY_TEXT && ascii85_follows(&o.ty, key) {
                self.lex.seek(self.lex.offset() + legacy_data_end(self.lex.rest(), None));
            } else if ascii85_follows(&o.ty, key) {
                // The end may be split across two lines: skip past its first copy, as it is written.
                let rest = self.lex.rest();
                let end = crate::import::lex::ascii85_end(rest).and_then(|e| rest.get(e)).unwrap_or(&b"~>"[..]);
                let from = self.lex.offset();
                let data = self.lex.skip_past(end);
                if o.ty == "ForeignObject" {
                    self.foreign_data = Some(data.to_vec());
                } else if o.ty == "Binary" {
                    o.data.get_or_insert(from..self.lex.offset());
                }
            }
        }
    }

    /// `X=` in a `/Mask` dictionary: the opacity mask's art starts, read until its `X+`
    /// ([`Self::end_mask`]). In an envelope's dictionary, its `AIDeformArtKey` block starts
    /// ([`Reader::envelope_blocks`]). In the dictionary of text that was never updated, the art that
    /// stands for it starts ([`Self::open_legacy_text`]).
    fn open_mask_object(&mut self, hidden: bool) -> Result<(), String> {
        if let Some(Frame { kind: Kind::Obj(o), .. }) = self.frames.last()
            && o.ty == "ArtDictionary"
            && o.get("AIDeformOptionsKey").is_some()
        {
            // One entry for each open dictionary, however many `X=` it has.
            if self.envelope_blocks.last() != Some(&self.frames.len()) {
                self.envelope_blocks.push(self.frames.len());
            }
            return Ok(());
        }
        if matches!(self.frames.last(), Some(Frame { kind: Kind::Obj(o), .. }) if o.ty == LEGACY_TEXT) {
            return self.open_legacy_text(hidden);
        }
        if !matches!(self.frames.last(), Some(Frame { kind: Kind::Obj(o), .. }) if o.ty == "Mask") {
            // `X=` also introduces a text object's frame, whose shape `text_frames` reads.
            self.begin_text_frame();
            return Ok(());
        }
        self.end_path_quietly();
        // The art goes on from the paint before the dictionaries it is in, which `begin_obj` set
        // aside: the writer leaves out paint that doesn't change, so a mask rectangle with no color
        // of its own takes the white of the art before it, not a fresh state's black, which hides
        // what it masks. Lock, visibility and transparency start afresh, as a dictionary's art does.
        if let Some(f) = self.frames.iter_mut().rev().take_while(|f| matches!(f.kind, Kind::Obj(_))).last() {
            f.gs.used_by_art();
            self.gs.take_paint(&f.gs);
            (self.pending_unread_fill, self.pending_unread_stroke) = (f.pending_unread_fill, f.pending_unread_stroke);
        }
        self.open(Kind::Mask, hidden)
    }

    /// `X+`: a dictionary's art block ends. The block of a dictionary whose `X=` opened no frame (an
    /// envelope's, in an opacity mask's art too) ends with the dictionary still innermost; an opacity
    /// mask's ends its art ([`Self::end_mask`]), and so does that of text that was never updated
    /// ([`Self::end_legacy_text`]).
    fn end_block(&mut self) -> Result<(), String> {
        if matches!(self.frames.last(), Some(Frame { kind: Kind::Obj(_), .. })) {
            if self.envelope_blocks.last() == Some(&self.frames.len()) {
                self.envelope_blocks.pop();
            }
            self.end_text_frame();
            return Ok(());
        }
        match self.frames.iter().rev().find(|f| matches!(f.kind, Kind::Mask | Kind::LegacyText)).map(|f| &f.kind) {
            Some(Kind::LegacyText) => self.end_legacy_text(),
            Some(_) => self.end_mask(),
            None => Ok(()),
        }
    }

    /// `LB`: a graph started in this layer that hasn't ended doesn't go on past it; the layer ends.
    fn layer_end(&mut self) -> Result<(), String> {
        if self.graph.as_ref().is_some_and(|g| g.frames >= self.frames.len()) {
            self.graph_plain();
            self.graph = None;
            self.warn(GRAPH_UNENDED);
        }
        self.end_layer_in_mask()
    }

    /// A placed file's `` ` ``: its matrix, box and path; a second one, or operands of another
    /// shape, leave it unreadable.
    fn place_tick(&mut self, vals: &[V], hidden: bool) {
        let unseen = hidden || self.gs.hidden || !self.containers_show();
        let p = self.place.get_or_insert_with(|| Place { hidden: unseen, ..Place::default() });
        if p.ticked {
            p.broken = true;
        } else {
            p.ticked = true;
            match tick(vals) {
                Some((m, b, path)) => (p.matrix, p.bounds, p.path) = (Some(m), Some(b), path),
                None => p.broken = true,
            }
        }
    }

    /// `(…) Xt n XD`: pen samples for the preceding object. The reader marks the object to keep
    /// its drawn look if a Calligraphic setting varies with the pen or an Art brush has two different
    /// pen widths and follows no width profile ([`Self::style_marker`]).
    fn pen_samples_op(&mut self) {
        if !self.after_object || self.pen_samples.len() >= self.node_room.most {
            return;
        }
        if let Some(n) = self.frames.last().and_then(|f| f.children.last()) {
            self.pen_samples.insert(n.id);
        }
    }

    /// `/identifier (string) XT` (version 7 specification §7): a tag on the object before it. The
    /// `AdobeURL` tag sets the object's URL, and every other tag is added to the object's data in
    /// order, up to [`MAX_TAGS`]. The brushed-path tag ([`super::brushed_path::TAG`]) is ignored when
    /// its string is empty. Tags with no preceding object, an empty identifier, or an identifier or
    /// string longer than [`MAX_TAG_TEXT`] bytes are ignored, as are tags in a pattern's or brush's
    /// art. A compound clipping path's tags stay with the clipping path itself.
    fn object_tag(&mut self, vals: &[V], hidden: bool) {
        let [.., V::Name(id), V::Str(value)] = vals else {
            self.note_unknown("XT", hidden);
            return;
        };
        let too_long = id.len() > MAX_TAG_TEXT || value.len() > MAX_TAG_TEXT;
        if id.is_empty() || (id == super::brushed_path::TAG && value.is_empty()) || too_long || !self.after_object || self.pattern.is_some() {
            return;
        }
        let (id, value) = (id.clone(), obj::text(value));
        let Some(kids) = self.frames.last_mut().map(|f| &mut f.children) else { return };
        let Some(mut at) = kids.len().checked_sub(1) else { return };
        if at > 0 && kids.get(at).is_some_and(|n| self.clip_fills.contains(&n.id)) {
            at -= 1;
        }
        let Some(n) = kids.get_mut(at) else { return };
        n.edit_attrs(|a| {
            if id == URL_TAG {
                a.url = value;
            } else if a.data.len() < MAX_TAGS {
                a.data.push((id, value));
            }
        });
    }

    pub(super) fn op(&mut self, w: &str, hidden: bool) -> Result<(), String> {
        self.apply_op(w, hidden)?;
        // Ending a placed file can read the EPS file it includes, whose own placed files are read
        // the same way: only this small frame is on the stack for each.
        if std::mem::take(&mut self.place_ended) {
            self.end_place(hidden)?;
        }
        Ok(())
    }

    /// The operator `w`, but for the placed file it ends ([`Self::op`]).
    #[inline(never)]
    fn apply_op(&mut self, w: &str, hidden: bool) -> Result<(), String> {
        // The record of a blend or a brushed path ends at the latest here.
        self.end_blend();
        self.end_brushed_path();
        match w {
            // The writer's placeholder for a number the object doesn't have (a radial gradient's
            // highlight `-- -- angle length Bh`): a NaN keeps the other operands where they are.
            "--" => return self.push(V::Num(f64::NAN)),
            "[" => {
                // Drop marks that operators have taken off, so `marks` is the open nesting.
                while self.marks.last().is_some_and(|&m| !matches!(self.stack.get(m), Some(V::Mark))) {
                    array_slots_looked_at(1);
                    self.marks.pop();
                }
                // Arrays nest as deep as their `[`s; dropping a deeper one would overflow the stack.
                if self.marks.len() >= MAX_DEPTH {
                    return Err("its objects are nested too deeply".into());
                }
                self.marks.push(self.stack.len());
                return self.push(V::Mark);
            }
            "]" => return self.end_array(),
            ":" => return self.begin_obj(hidden),
            "," => {
                self.add_object_entry();
                return Ok(());
            }
            ";" => return self.end_obj(),
            "X=" => return self.open_mask_object(hidden),
            "X+" => return self.end_block(),
            _ => {}
        }
        self.state_block_continues(w);
        let look_ended = std::mem::take(&mut self.look_ended);
        // A state block's operators before its `XW` don't end what follows an object.
        self.look_ended = look_ended.filter(|_| self.after_object && w != "XW");
        let group_ended = std::mem::take(&mut self.group_ended);
        // A group's state block can have the stroke style before its `Xd`.
        self.group_ended = group_ended && sets_stroke_style(w);
        let mesh_ended = std::mem::take(&mut self.mesh_ended);
        let vals = self.operands();
        let vals = self.take_head(vals);
        if w == "XW"
            && !self.unread_mask_owners.is_empty()
            && Self::nums(&vals).last() == Some(&1.0)
            && vals.iter().any(|v| v.text().is_some_and(|style| !style.is_empty()))
            && let Some(kinds) = self.last_unread_mask_kinds()
        {
            return Err(super::super::unread_error(kinds.iter()));
        }
        if self.graph_record(w, &vals, hidden, (group_ended, mesh_ended)) {
            return Ok(());
        }
        // Only `Bh` reads an undefined number. Anywhere else it would reach a point or a size, so
        // the operator is one the reader doesn't know, as before.
        if w != "Bh" && !self.frames.is_empty() && vals.iter().any(|v| matches!(v, V::Num(n) if n.is_nan())) {
            self.note_unknown("--", hidden);
            return Ok(());
        }
        if let Some(d) = self.gradient_def.as_mut() {
            match w {
                "Bs" => d.stop(&vals, &mut self.stop_spots, &mut self.names),
                "BD" => {
                    if let Some((name, g)) = self.gradient_def.take().and_then(GradientDef::finish) {
                        self.global_names.define(Global::Gradient, &name);
                        self.gradients.insert(name, g);
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        if w == "X!" || self.mesh.is_some() {
            let name = vals.iter().rev().find_map(|v| if let V::Name(n) = v { Some(n.as_str()) } else { None });
            match (w, name) {
                ("X!", Some("Mesh")) => {
                    self.end_path_quietly();
                    self.mesh = Some((crate::import::ai::mesh::MeshReader::after(self.mesh_link_bytes), hidden));
                    return Ok(());
                }
                ("X!", Some("End")) if self.mesh.is_some() => return self.end_mesh(),
                ("X#", _) => {
                    self.mesh_entry(&vals);
                    return Ok(());
                }
                _ if self.mesh.is_some() => return Ok(()),
                _ => {}
            }
        }
        match w {
            // Containers.
            "u" => {
                self.end_path_quietly();
                self.open(Kind::Group, hidden)?
            }
            "*u" => {
                self.end_path_quietly();
                self.open(Kind::Compound, hidden)?
            }
            // A wraparound group takes no operands and isn't an element of a compound path.
            "*w" | "*W" if !vals.is_empty() => return Err(format!("`{w}` takes no operands")),
            "*w" if self.frames.iter().any(|f| matches!(f.kind, Kind::Compound)) => {
                return Err("a wraparound group is inside a compound path".into());
            }
            "*w" => {
                self.end_path_quietly();
                self.open(Kind::Wrap, hidden)?
            }
            "q" => {
                self.end_path_quietly();
                self.open(Kind::Clip, hidden)?
            }
            "U" | "*U" | "*W" | "Q" => self.end_container(w, hidden)?,
            "Lb" => {
                self.begin_hidden_layer(hidden)?;
                self.layer_attrs(&vals)
            }
            "Ln" => {
                if let Some(Frame { kind: Kind::Layer(a), .. }) = self.frames.last_mut() {
                    a.name = vals.iter().rev().find_map(|v| self.names.text(v)).unwrap_or_default();
                    a.named = true;
                }
            }
            "LB" => self.layer_end()?,
            // Paths.
            "m" | "l" | "L" | "c" | "C" | "v" | "V" | "y" | "Y" => self.path_op(w, &vals)?,
            "h" => close(&mut self.path),
            // Ends a path that stays open.
            "H" => {}
            "W" => self.clip_next = true,
            "Mb" | "Mv" | "Md" | "ME" | "MB" | "Mi" => self.multi_mask_op(w)?,
            // A text object's frame or path.
            "N" | "n" | "F" | "f" | "S" | "s" | "B" | "b" if self.in_text_path() => self.text_path(Some(w)),
            "N" if self.mask_tail => {
                self.uncolorized_mask();
                self.paint(w, hidden, false)?
            }
            // Ends an image mask that keeps the fill color.
            "F" if self.mask_tail => {
                self.mask_tail = false;
                self.paint(w, hidden, false)?
            }
            "N" | "n" | "F" | "f" | "S" | "s" | "B" | "b" => self.paint(w, hidden, false)?,
            "*" => {
                let op = vals.iter().rev().find_map(V::text).unwrap_or_else(|| "N".into());
                self.paint(&op, hidden, true)?;
            }
            // Colours.
            "g" | "G" | "k" | "K" | "x" | "X" | "Xa" | "XA" | "Xx" | "XX" | "Xk" | "XK" | "Xs" | "XS" | "Xz" | "XZ" => self.color(w, &vals),
            "p" | "P" => self.pattern_paint(w, &vals),
            // A pattern's definition ends.
            "E" if self.pattern.is_some() => self.done = true,
            "O" => self.gs.overprint_fill = Self::nums(&vals).last() == Some(&1.0),
            "R" => self.gs.overprint_stroke = Self::nums(&vals).last() == Some(&1.0),
            "XR" => self.gs.rule = if Self::nums(&vals).last() == Some(&1.0) { FillRule::EvenOdd } else { FillRule::NonZero },
            // Show Center (§12): 1 shows the center point of the paths that follow, and 0 leaves
            // them at their default, which hides it on an imported path.
            "Ap" => match Self::nums(&vals).last().copied() {
                Some(1.0) => self.gs.show_center = Some(true),
                Some(0.0) => self.gs.show_center = None,
                _ => {}
            },
            // Object tags (§7): `/identifier (string) XT` after the object it tags. The state written
            // after a group or a mesh is still theirs after its tags.
            "XT" => {
                self.object_tag(&vals, hidden);
                (self.group_ended, self.mesh_ended) = (group_ended, mesh_ended);
            }
            "w" => {
                if let Some(v) = Self::nums(&vals).last().filter(|v| v.is_finite() && **v >= 0.0) {
                    self.gs.width = *v;
                }
            }
            "J" => self.gs.cap = line_cap(&vals),
            "j" => self.gs.join = line_join(&vals),
            "M" => self.gs.miter = miter_limit(&vals).unwrap_or(self.gs.miter),
            "d" => self.gs.dash = dashes(&vals),
            "D" => {
                // The published Adobe Illustrator File Format Specification (version 3.0), §6.8,
                // permits `u` groups of compound members.
                // Their explicit winding declarations describe subpaths, not separate paints;
                // modern streams can also end these groups with `9 () XW`.
                if self.frames.iter().rev().skip(1).find(|f| !is_legacy_text(f)).is_some_and(|f| matches!(f.kind, Kind::Compound))
                    && let Some(f) = self.frames.last_mut().filter(|f| matches!(f.kind, Kind::Group))
                {
                    f.compound_members = true;
                }
            }
            // Transparency and state.
            "Xy" => self.transparency(&vals, mesh_ended),
            "Xd" if group_ended => self.group_state_without_transparency(),
            // `0 Ae` can stand between a look's end and the `XP` of the plug-in group it is.
            "Ae" => self.look_ended = look_ended,
            "Xw" => {
                self.gs.hidden = Self::nums(&vals).last() == Some(&1.0);
                self.says_hidden = true;
            }
            "A" => {
                self.gs.locked = Self::nums(&vals).last().is_some_and(|&v| v != 0.0);
                self.lock_serial += 1;
                self.gs.lock_origin = self.gs.locked.then_some(self.lock_serial);
            }
            "XW" => self.state_marker(&vals, hidden, look_ended),
            // Gradients.
            "Bd" => self.gradient_def = GradientDef::begin(&vals, &mut self.names),
            "Bs" | "BD" => {}
            "Bb" => self.instance = Some(Instance::begin(&vals)),
            "Bg" => {
                if let Some(i) = self.instance.as_mut() {
                    i.bg(&vals, &mut self.names);
                }
            }
            "Bm" => {
                if let Some(i) = self.instance.as_mut() {
                    i.bm(&vals);
                }
            }
            "Xm" => {
                if let Some(i) = self.instance.as_mut() {
                    i.xm(&vals);
                }
            }
            "Bh" => {
                if let Some(i) = self.instance.as_mut() {
                    i.bh(&vals);
                }
            }
            "BB" => {
                // An instance that closes with no path to paint is an object's own note of its
                // gradient, written after it: it paints nothing (not the next path either).
                if let Some(i) = self.instance.take()
                    && !self.path.elements().is_empty()
                {
                    self.set_instance(&i);
                }
                // `1 BB` strokes the path the gradient just filled, `2 BB` closes it first (§3.5.3).
                if let Some(f) = Self::nums(&vals).last()
                    && (*f == 1.0 || *f == 2.0)
                {
                    self.stroke_last(*f == 2.0);
                }
            }
            // Images.
            "XN" => {
                if let Some(r) = self.raster.as_mut() {
                    r.space = vals.iter().rev().find_map(V::text);
                }
            }
            // `n [… (name) /Separation] XC`: the image's samples are in that ink. A device
            // space (`/DeviceGray XC` after a linked image's file name) changes nothing read here.
            "XC" => {
                let ink = paint::separation_ink(&vals, &mut self.names);
                if let Some(r) = self.raster.as_mut() {
                    r.ink = ink;
                }
            }
            // Placed files.
            // `[a b c d tx ty] llx lly urx ury (path) `` ` ``, three more numbers before the path in
            // newer files: the version 7 form has no `%AI5_BeginPlace` before it. Before the art,
            // the setup's procedures run.
            "`" if self.place.is_some() || !self.frames.is_empty() => self.place_tick(&vals, hidden),
            "~" if self.place.is_some() => self.place_ended = true,
            // Type in the legacy format.
            "To" => self.begin_text(&vals, hidden),
            "Tp" => self.begin_text_path(&vals),
            "TP" => self.end_text_path(),
            "TO" => self.end_text(hidden)?,
            // `(text) justified TS`, special characters (§22.6): the reader adds its characters like `Tx`.
            "Tx" | "Tj" | "TX" | "TS" => self.text_body(w, &vals),
            "Tr" | "Tf" | "Ts" | "Tz" | "Tt" | "TA" | "Tl" | "Ta" | "Ti" | "TC" | "TW" | "Tq" | "Th" | "TV" | "Tv" | "Ty" | "TY" | "Tg" | "Xb"
            | "Xe" | "XB" | "XL" | "TG" | "Xu" | "Tu" => {
                self.text_attr(w, &vals);
            }
            // A kerning pair (`Tk`, `TK` in overflow text, §15.4.6.1) and discretionary hyphens
            // (`T+`, `T-`, §15.4.10.1).
            "Tk" | "TK" => self.text_kern(&vals),
            "T+" => self.discretionary_hyphen(false),
            "T-" => self.discretionary_hyphen(true),
            // Final-form positions (§15.4.7: `Tc Tw Tm Td T* TR`, printing only), which the type's
            // layout computes again.
            "Tc" | "Tw" | "Tm" | "Td" | "T*" | "TR" => {}
            // `TM` (pop text matrix) and `Te` (end render), listed in §22.6, keep nothing either; the
            // reader takes `Te` with any number of operands.
            "TM" | "Te" => {}
            "TE" => self.te(&vals),
            "TZ" => self.tz(&vals),
            // An image whose samples follow in comment lines (read at `%AI5_EndRaster`).
            "XI" if self.raster.is_some() => {
                let max = self.sample_bytes(&vals);
                // This image takes the place of one whose samples nothing ended.
                if self.raster.as_ref().is_some_and(|r| r.operands.is_some()) {
                    self.images_incomplete = true;
                    self.count_open_image();
                }
                let hidden = self.gs.hidden && !self.in_compound();
                if let Some(r) = self.raster.as_mut() {
                    r.operands = Some(vals);
                    r.max = max;
                    (r.hidden, r.counted) = (hidden, false);
                }
            }
            // A linked image (§8.2, §8.3): `(path) modified XG` names the file of the `XF` image after
            // it, which has `XI`'s operands and no samples.
            "XG" | "XF" => self.image_link_op(w, vals, hidden)?,
            "XP" => self.plugin_op(&vals, hidden, look_ended)?,
            "XD" => self.pen_samples_op(),
            _ if IGNORED.contains(&w) => {}
            // Before the art, the setup runs procedures of the printing format.
            _ if self.frames.is_empty() => {}
            _ => self.note_unknown(w, hidden),
        }
        Ok(())
    }

    /// `(name) 1 0 n XP`: a plug-in's group ends, after the end of the look `look_ended`. The `n` bytes of
    /// a blend's or a brushed path's record follow on `%` lines.
    fn plugin_op(&mut self, vals: &[V], hidden: bool, look_ended: Option<NodeId>) -> Result<(), String> {
        use crate::import::ai::blend::{MAX_RECORD, PLUGIN};
        if let Some(kinds) = self.last_unread_mask_kinds() {
            return Err(super::super::unread_error(kinds.iter()));
        }
        let name = vals.iter().find_map(V::text).unwrap_or_default();
        let len = Self::nums(vals).last().copied().unwrap_or(0.0);
        if name == PLUGIN && len.is_finite() && len > 0.0 && len <= MAX_RECORD as f64 {
            self.blend_record = Some((len as usize, vec![]));
        } else if !self.begin_brushed_path(&name, len, hidden, look_ended) {
            self.end_plugin_group(&name, look_ended);
            if name == PLUGIN {
                self.unread_blend_ended(false);
            }
        }
        Ok(())
    }

    /// The `XP` of a group of the plug-in `name`, after the end of the look `look_ended`. An
    /// envelope's drawn art is before it. Another plug-in's group counts as [`Reader::skipped`].
    pub(super) fn end_plugin_group(&mut self, name: &str, look_ended: Option<NodeId>) {
        // The drawn art just ended (`U`, or its `9 () XW` after that): what follows is its.
        let drawn = self.frames.last().and_then(|f| f.children.get(last_kept(&f.children, &self.legacy_left_out)?));
        let shows = drawn.is_none_or(|n| n.visible);
        let id = drawn.map(|n| n.id);
        let ended = id.is_some() && look_ended == id;
        if name == crate::import::ai::envelope::PLUGIN {
            self.end_envelope();
        } else if name == super::live_paint::PLUGIN && self.end_live_paint() {
            // Its faces and edges are read, but the group's own style can't paint them.
            self.partly_read.extend(id.filter(|_| ended));
        } else {
            // What the plug-in draws from its group isn't read.
            self.skip_if(shows);
            if name == super::trace::PLUGIN {
                self.end_trace();
            } else if name == super::perspective::PLUGIN {
                self.end_perspective_group();
            } else {
                // Nor can the group's own style paint it.
                self.partly_read.extend(id.filter(|_| ended));
            }
        }
        if ended {
            self.plugin_group_ended();
        }
    }

    /// `%AI5_BeginLayer`: a layer opens.
    pub(super) fn begin_layer(&mut self) -> Result<(), String> {
        self.multi_mask_layer_starts()?;
        // Type in a sublayer can wrap around what is above it in the layer that holds the sublayer.
        self.type_in_layer &= self.frames.iter().any(|f| matches!(f.kind, Kind::Layer(_)));
        self.open(Kind::Layer(Box::default()), false)?;
        self.multi_mask_go_on();
        Ok(())
    }

    /// An `Lb` on a `%_` line (`hidden`) opens its layer, one in an opacity mask's art for example: the
    /// scanner skips the `%_%AI5_BeginLayer` before it as a comment. A layer whose `%AI5_BeginLayer` was
    /// read, and which has no options yet, is the one the `Lb` is for.
    fn begin_hidden_layer(&mut self, hidden: bool) -> Result<(), String> {
        let begun = matches!(self.frames.last(), Some(Frame { kind: Kind::Layer(a), .. }) if a.color.is_none());
        if hidden && !begun { self.begin_layer() } else { Ok(()) }
    }

    /// `… Lb`: a layer's options, `visible preview unlocked printing dimmed`, then the colour index
    /// and its RGB. The colour index is at 5 with fewer than ten operands, 6 with ten to twelve
    /// (`masks` before it) and 7 with thirteen or more (one more flag before it). Four places after
    /// the colour index comes the template flag (eleven operands or more), then the dimming
    /// percentage (twelve or more, else 50). A fourteenth operand changes nothing here.
    fn layer_attrs(&mut self, vals: &[V]) {
        let n = Self::nums(vals);
        let Some(Frame { kind: Kind::Layer(a), .. }) = self.frames.last_mut() else { return };
        let flag = |i: usize, default: bool| n.get(i).map_or(default, |v| *v != 0.0);
        a.visible = flag(0, true);
        a.preview = flag(1, true);
        a.locked = !flag(2, true);
        a.printable = flag(3, true);
        let at = 5 + usize::from(n.len() >= 10) + usize::from(n.len() >= 13);
        a.template = flag(at + 4, false);
        let dim_pct = n.get(at + 5).copied().filter(|v| v.is_finite()).unwrap_or(50.0).clamp(0.0, 100.0);
        a.dim = flag(4, false).then_some(dim_pct.round() as u8);
        let index = n.get(at).copied().unwrap_or(0.0);
        let rgb = |i: usize| n.get(at + i).map_or(0, |v| v.clamp(0.0, 255.0) as u8);
        // The file numbers some presets differently from `LAYER_COLORS` (#6502).
        a.color = Some(if (0.0..vectorcraft_doc::LAYER_COLORS.len() as f64).contains(&index) && index.fract() == 0.0 {
            LayerColor::Preset(crate::ai_ops::preset_of_ai_layer_index(index as u8))
        } else {
            LayerColor::Custom([rgb(1), rgb(2), rgb(3)])
        });
    }

    /// `(name) x y scaleX scaleY angle reflect axis shear shearAxis [matrix] p` (`P`: the stroke's):
    /// the pattern swatch `name`, its space taken to art space by the matrix. A pattern this hasn't
    /// read can't be drawn. For a pattern defined in the version 7 form, the other operands are
    /// applied in order before the initial matrix ([`pattern_controls`]).
    fn pattern_paint(&mut self, w: &str, vals: &[V]) {
        // In the setup it paints nothing (and the art's space isn't fixed yet).
        if self.frames.is_empty() {
            return;
        }
        if w == "p" {
            self.gs.fill_for = SetFor::Next;
        } else {
            self.gs.stroke_for = SetFor::Next;
        }
        let space = self.space();
        let patterns = FilePatterns { tiles: &self.pattern_tiles, v7: &self.v7_patterns, shown: &self.global_names, space };
        let Some((name, p)) = patterns.paint(vals, &mut self.names) else {
            self.unread_pattern(w);
            return;
        };
        self.painted_patterns.insert(name);
        if w == "p" {
            self.pending_unread_fill = false;
            self.gs.fill = p;
        } else {
            self.pending_unread_stroke = false;
            self.gs.stroke = p;
        }
    }

    /// `w` (`p` or `P`) names a pattern that isn't read: until another paint is set, what is filled
    /// or stroked has that pattern, not the paint before it, on layers that don't show too.
    fn unread_pattern(&mut self, w: &str) {
        if w == "p" {
            self.pending_unread_fill = true;
        } else {
            self.pending_unread_stroke = true;
        }
        // In a pattern's definition, only art painted with it makes the tile unreadable (see `paint`).
        if self.pattern.is_none() && (!self.shown() || self.gs.hidden) {
            self.hidden_unread.insert("pattern fills".into());
        }
    }

    fn color(&mut self, w: &str, vals: &[V]) {
        let Some((p, named)) = paint::color_op_in(w, vals, &mut self.names) else { return };
        // Registration (`Xs`, `Xz`) says nothing of the document's colour model.
        let registration = matches!(w, "Xs" | "XS" | "Xz" | "XZ") || p.is_registration();
        match p.color().filter(|_| !registration) {
            Some(vectorcraft_color::Color::Rgb { .. }) => self.rgb_colors += 1,
            Some(vectorcraft_color::Color::Cmyk { .. }) => self.cmyk_colors += 1,
            _ => {}
        }
        self.cmyk_black_set |= p == Paint::solid(default_black(ColorMode::Cmyk));
        self.rgb_black_set |= p == Paint::solid(default_black(ColorMode::Rgb));
        if let Some(n) = named {
            self.spots.push(n);
        }
        // A colour set after a gradient instance that painted nothing (`Bb` … `0 BB` with no
        // path) is the next object's paint, not the gradient.
        if w.ends_with(|c: char| c.is_ascii_lowercase()) {
            self.gs.fill = p;
            self.gs.fill_for = SetFor::Next;
            self.pending_fill = None;
            self.pending_unread_fill = false;
            if let Some(head) = self.symbol.as_mut() {
                head.missing_fill = false;
            }
        } else {
            self.gs.stroke = p;
            self.gs.stroke_for = SetFor::Next;
            self.pending_stroke = None;
            self.pending_unread_stroke = false;
            if let Some(head) = self.symbol.as_mut() {
                head.missing_stroke = false;
            }
        }
    }

    /// Operator `w` ends what follows an object (its name, transparency and style) unless it is part
    /// of a state block.
    /// The state block of a layer whose art ended (`Xy`, `Xd`, `XW`, then `LB`) is read at the
    /// `LB`, and can have the stroke style between its `Xy` and `Xd`: that keeps the layer's state,
    /// and what a mesh, blend or plug-in group before it had (`mesh_undo`).
    /// After an image, read or not, the operators that end its raster (`XH`, `Xr` and the `N` after
    /// `%AI5_EndRaster`, or the `F` after an image mask's) keep it the object that its name, opacity
    /// mask and style marker go to.
    /// A plug-in group's `XP` ends what follows the group's drawn art and starts what follows the
    /// plug-in group ([`Self::plugin_group_ended`]).
    /// Any operator also ends what follows a layer's name (its dictionary).
    fn state_block_continues(&mut self, w: &str) {
        if let Some(Frame { kind: Kind::Layer(a), .. }) = self.frames.last_mut() {
            a.named = false;
        }
        if self.image_tail && (matches!(w, "XH" | "XT" | "Xr" | "N") || (w == "F" && self.mask_tail)) {
            return;
        }
        self.image_tail = false;
        self.mask_tail = false;
        // An object's tags (`XT`, and a graph's `Go`) and samples of the pen (`Xt`, `XD`) follow it
        // one after another, and an image's tags follow the `XH` that ends its data.
        if matches!(w, "Xy" | "Xd" | "XW" | "BB" | "LB" | "XT" | "XH" | "Go" | "Xt" | "XD") {
            return;
        }
        self.set_after_object(false);
        self.plugin_ended = None;
        self.legacy_apart = None;
        // A multi-layer mask's end (`MB`, `Mi` before it) draws nothing: the layer's state, or one that
        // is the last object's or the layer's, is still so.
        if !sets_stroke_style(w) && !matches!(w, "MB" | "Mi") {
            self.layer_state = None;
            self.mesh_undo = None;
            self.container_undo = None;
        }
    }

    /// `n (style) XW`: the end of a state block, or a style marker ([`Self::style_marker`]).
    fn state_marker(&mut self, vals: &[V], hidden: bool, look_ended: Option<NodeId>) {
        let code = Self::nums(vals).last().copied();
        // An object's own state block ends `6 () XW`: an `Xy` after a mesh's end was the mesh's.
        if code == Some(6.0) && self.mesh_undo.take().is_some() {
            self.layer_state = None;
        }
        // So was one after an object that is left out, whatever ends its block: only the layer's ends `7 () XW`.
        if self.after_unread_object && code != Some(7.0) {
            self.layer_state = None;
        }
        match code {
            Some(6.0) => self.container_undo = None,
            Some(7.0) => {
                self.last_object_before_layer_state();
                self.layer_state_block();
            }
            Some(9.0) => self.end_look(look_ended),
            _ => {}
        }
        self.style_marker(vals, hidden)
    }

    /// `7 () XW` ends a layer's own state block (after its art, before `LB`): an `Xy` or `Xd` that
    /// went to the layer's last group, compound path, symbol instance, envelope or blend, right after
    /// its end, was the layer's.
    fn layer_state_block(&mut self) {
        let Some((id, before)) = self.container_undo.take() else { return };
        let gs = &self.gs;
        let state = (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
        let Some(n) = self.layers_object(id) else { return };
        (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) = before;
        self.restore_paths_transparency(id);
        self.layer_state = Some(state);
    }

    /// A group's own state (`Xd`, `6 () XW`) without an `Xy` keeps the current transparency, as
    /// the file's PDF part draws it. A look's group (`9 () XW`) has no state of its own.
    fn group_state_without_transparency(&mut self) {
        let gs = &self.gs;
        let state = (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
        let in_layer = matches!(self.frames.last(), Some(Frame { kind: Kind::Layer(_), .. }));
        // Not `last_object`: a stroke style before the `Xd` ends what follows the group.
        if self.parts_transparency() {
            return;
        }
        let last = self.frames.last_mut().and_then(|f| f.children.last_mut());
        if let Some(n) = last.filter(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Envelope { .. } | NodeKind::Blend { .. })) {
            let (id, before) = (n.id, (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape));
            (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) = state;
            // The layer's instead when the layer's `7 () XW` follows (`layer_state_block`).
            self.container_undo = in_layer.then_some((id, before));
            self.replace_paths_transparency(id);
        }
    }

    /// `mode opacity isolate knockout shape Xy`; after a group's end, a symbol instance, text that
    /// was never updated whose art is one clipping path or a compound clipping path that is type alone
    /// ([`Reader::legacy_clip`]), theirs too, and
    /// right after a gradient mesh's `/End X!`, a blend's record or a plug-in group's `XP` (before
    /// their `Xd` and `6 () XW`), theirs, unless the layer's `LB` follows: then it is the layer's
    /// ([`Self::last_object_before_layer_state`]).
    fn transparency(&mut self, vals: &[V], mesh_ended: bool) {
        let n = Self::nums(vals);
        let [mode, opacity, rest @ ..] = n.as_slice() else { return };
        let gs = &mut self.gs;
        gs.blend = BLENDS.get(*mode as usize).copied().filter(|_| *mode >= 0.0).unwrap_or(BlendMode::Normal);
        gs.opacity = if opacity.is_finite() { opacity.clamp(0.0, 1.0) as f32 } else { 1.0 };
        gs.isolate = rest.first().is_some_and(|v| *v != 0.0);
        gs.knockout = match rest.get(1).map(|v| *v as i64) {
            Some(1) => Knockout::On,
            Some(2) => Knockout::Neutral,
            _ => Knockout::Off,
        };
        gs.knockout_shape = rest.get(2).is_some_and(|v| *v != 0.0);
        let gs = self.gs.clone();
        let in_layer = matches!(self.frames.last(), Some(Frame { kind: Kind::Layer(_), .. }));
        let (plugin_group, clip) = (self.plugin_group, self.legacy_clip);
        // The drawn steps of a blend that waits for its type take the blend's state.
        let waits = self.last_object().map(|n| n.id).is_some_and(|id| self.waits_as_blend(id));
        // A mesh whose patches don't make one grid is a group of them.
        let mesh = |n: &Node| mesh_ended && matches!(n.kind, NodeKind::Mesh(_) | NodeKind::Group { .. });
        let own = |n: &Node| mesh(n) || matches!(n.kind, NodeKind::Blend { .. }) || waits || plugin_group == Some(n.id);
        if let Some(n) = self.last_object().filter(|n| own(n)) {
            // The mesh's, blend's or plug-in group's, or the layer's when it is the layer's last object:
            // kept for either.
            let (id, before) = (n.id, (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape));
            (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) = (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
            self.mesh_undo = Some((id, before));
            self.replace_paths_transparency(id);
            self.layer_state = in_layer.then_some((gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape));
        } else if self.after_object && self.parts_transparency() {
            // A container's whose objects are parts of the compound path around it.
            self.layer_state = None;
        } else if let Some(n) = self.last_object().filter(|n| matches!(n.kind, NodeKind::Group { .. } | NodeKind::Compound { .. })) {
            let (id, before) = (n.id, (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape));
            (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) = (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
            // The layer's instead when the layer's `7 () XW` follows (`layer_state_block`).
            self.container_undo = in_layer.then_some((id, before));
            self.replace_paths_transparency(id);
            self.layer_state = None;
        } else if let Some(n) = self.last_object().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. }) || clip == Some(n.id)) {
            // A symbol instance's or such text's, as a group's.
            let before = (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape);
            (n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) = (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
            let (id, look) = (n.id, look_of(n));
            // Type then counts as painted with it in the compound path around it.
            if let Some(painted) = self.type_looks.get_mut(&id) {
                *painted = look;
            }
            // It isn't carried over from before a text around it that was never updated.
            self.carried_looks.remove(&id);
            self.container_undo = in_layer.then_some((id, before));
            self.layer_state = None;
        } else {
            // After a layer's art and before its `LB`: the layer's own state (#2003). Kept until
            // an operator that isn't part of the state block (or the `LB` that takes it) says the
            // art moves on, so a path's state before its paint isn't read as its layer's. One read
            // before it was the last object's then.
            if in_layer {
                (self.mesh_undo, self.container_undo) = (None, None);
            }
            self.layer_state = in_layer.then_some((gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape));
        }
        self.note_state();
    }

    /// Inside a dictionary in the art (a text's frame, a mask's art), the transparency just set
    /// stays after the dictionary: the writer goes on from it, so the objects after an area text
    /// whose frame sets one have no `Xy` of their own. What it is set in is noted everywhere, also in a symbol's art
    /// ([`GState::set_in`](super::types::GState::set_in)).
    fn note_state(&mut self) {
        self.gs.set_in = self.legacy_texts();
        let gs = &self.gs;
        let state = (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape);
        if self.frames.iter().any(|f| matches!(f.kind, Kind::Layer(_)))
            && let Some(f) = self.frames.iter_mut().rev().find(|f| matches!(f.kind, Kind::Obj(_)))
        {
            f.state = Some(state);
        }
    }

    /// A dictionary's art set transparency `state` (see [`Self::note_state`]): it is the current
    /// one now, and the enclosing dictionary's.
    pub(super) fn keep_state(&mut self, state: ObjectState) {
        let gs = &mut self.gs;
        (gs.opacity, gs.blend, gs.isolate, gs.knockout, gs.knockout_shape) = state;
        self.note_state();
    }

    /// Read the heads of the arrowhead symbols the art styles' strokes name into
    /// [`Reader::arrowheads`] ([`crate::import::ai::arrowhead::head`]), each symbol once. Called
    /// when the styles are read and again when the symbols have all been read ([`Self::check_symbols`]),
    /// for a file that defines its symbols after its styles: a name with no symbol read yet is
    /// left for then. `listed`: those that the parts read of the listed styles name too
    /// ([`crate::import::ai::style::ArtStyle::partial`]).
    pub(super) fn read_arrowheads(&mut self, listed: bool) {
        use crate::import::ai::style::StyleItem;
        let partial = self.style_list.iter().filter(|_| listed).filter_map(|raw| self.styles.get(&self.names.quiet(raw))?.partial.as_deref());
        let items = self.styles.values().flat_map(|st| &st.items).chain(partial.flat_map(|rest| &rest.style.items));
        for item in items {
            let StyleItem::Stroke { arrows: Some(arrows), .. } = item else { continue };
            for name in arrows.symbols() {
                if self.arrowheads.contains_key(name) {
                    continue;
                }
                let symbol = self.symbol_names.get(name).and_then(|named| self.doc.symbols.iter().find(|s| &s.name == named));
                if let Some(s) = symbol {
                    let head = crate::import::ai::arrowhead::head(name, &s.art).map(Arc::new);
                    self.arrowheads.insert(name.to_string(), head);
                }
            }
        }
    }

    /// Brings [`Reader::brushes_kept`] up to date with the brushes and brush art read so far.
    fn note_brushes_kept(&mut self) {
        use super::super::brush;
        let read = (self.brush_drafts.len(), self.brush_art_sections);
        if self.brushes_kept.read != read {
            brush::note_art(&self.brush_drafts, &self.brush_art, &mut self.brushes_kept.art);
            self.brushes_kept.kept = brush::kept_noted(&self.brush_drafts, &self.brushes_kept.taken, &self.brushes_kept.art);
            self.brushes_kept.taken.resize_with(self.brush_drafts.len(), Default::default);
            self.brushes_kept.read = read;
        }
    }

    /// The strokes with a brush of the listed art styles, whose brush the Brushes panel keeps and draws
    /// at the settings that the style gives it ([`super::super::brush::own_settings`]). Call it before
    /// [`Self::brush_library`], which takes the brushes.
    pub(super) fn style_brushes(&mut self) -> StyleBrushes {
        use crate::import::ai::brush::{PathBrush, own_settings};
        use crate::import::ai::style::StyleItem;
        self.note_brushes_kept();
        let mut kept = HashMap::new();
        for (draft, _) in self.brush_drafts.iter().zip(&self.brushes_kept.kept).filter(|(_, kept)| **kept) {
            kept.entry(draft.name.as_str()).or_insert(draft);
        }
        let own = |item: &StyleItem| {
            let StyleItem::Stroke { brush: Some((name, settings)), .. } = item else { return None };
            if matches!(settings, PathBrush::Calligraphic { known_variations: false, .. }) {
                return None;
            }
            own_settings(kept.get(name.as_str())?, settings, &self.brushes_kept.art)
        };
        let mut found = StyleBrushes::new();
        for raw in &self.style_list {
            let name = self.names.quiet(raw);
            if found.contains_key(&name) {
                continue;
            }
            let Some(st) = self.styles.get(&name) else { continue };
            let whole = st.items.iter().map(own).collect();
            let part = st.partial.iter().flat_map(|rest| &rest.style.items).map(own).collect();
            found.insert(name, OwnBrushes { whole, part });
        }
        found
    }

    /// `9 () XW`: the group before it is an object's drawn look. The `XP` that can follow makes the
    /// one that just ended, `look_ended`, a plug-in group's drawn art.
    fn end_look(&mut self, look_ended: Option<NodeId>) {
        self.look_ended = look_ended.filter(|id| !self.compound_groups.contains(id));
        let last = self.frames.last().and_then(|f| f.children.last());
        if let Some(look) = last.filter(|n| matches!(n.kind, NodeKind::Group { .. }) && !self.compound_groups.contains(&n.id)) {
            self.looks.insert(look.id);
        }
    }

    /// Takes the type out of the drawn look of the text object that a marker `code` follows: how many
    /// copies of it the look had, and the object's id when the look draws its type.
    ///
    /// The type that a text object's look draws is the object's own, whatever comes of its style.
    /// The look is on plain lines and the object on `%_` lines. Where all is on `%_` lines, as in an
    /// opacity mask, a group can come before a text object with no look of its own: there only the
    /// `1 () XW` that ends an object with a look says that the group is its look.
    fn take_look_type(&mut self, code: f64, hidden: bool) -> (usize, Option<NodeId>) {
        if (!hidden || code == 1.0)
            && let Some(f) = self.frames.last_mut()
            && let [.., look, object] = f.children.as_mut_slice()
            && slot_of(object.name.as_deref()).is_some()
            && !super::is_look_slot(object.name.as_deref())
            && self.hidden_ids.contains(&object.id)
            && self.hidden_ids.contains(&look.id) == hidden
            && matches!(look.kind, NodeKind::Group { clip: false, .. } | NodeKind::Image(_))
        {
            let type_copies = strip_look_type(look);
            // `1 () XW` says that the object has a look, which may draw its type as paths or as an image.
            // A hidden object's look, hidden with it, draws once the object is shown.
            let (ids, states) = ((&self.hidden_ids, &self.kept_type), (&self.own_states, &self.joined_hidden));
            let has_look = code == 1.0 && !self.text_looks.contains_key(&look.id) && draws_once_shown(look, hidden, ids, states);
            return (type_copies, (type_copies > 0 || has_look).then_some(object.id));
        }
        (0, None)
    }

    /// `0 (style) XW` after an object: the file has no drawn look for it, as no effect of `style` draws
    /// anything on it (each is hidden, or was never drawn). The object, written without a fill or stroke,
    /// takes them from `style`, with the effects that are read, hidden. There is no look to check the
    /// style against. The parts of a compound path, which name the path's own style this way,
    /// are left as they are: the path paints them.
    fn style_without_look(&mut self, style: &str) {
        if self.in_compound() {
            return;
        }
        let space = self.space();
        self.note_brushes_kept();
        let Some(object) = self.frames.last_mut().and_then(|f| f.children.last_mut()) else { return };
        if self.legacy_left_out.contains(&object.id) {
            return;
        }
        let Some(whole) = self.styles.get(style) else {
            // A path with no paint of its own had what a style that the file doesn't define gave it.
            let unpainted = matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && object.appearance.items.is_empty();
            if unpainted {
                self.warn(super::types::APPEARANCE_LEFT_OUT);
            }
            return;
        };
        let parts = whole.parts();
        let left_out = whole.without_unread.is_some();
        let st = whole.without_unread.as_deref().unwrap_or(whole);
        if !self.style_room.read(parts) {
            if st.transparency.is_some() && unmatched_style_items(object, st, false).is_some() {
                self.apply_style_transparency(st.transparency, st.transparency_knockout_shape);
            }
            return self.warn(super::types::STYLES_PAST_LIMIT);
        }
        let mut st = st.clone();
        let mut hidden = false;
        for e in st.effects.iter_mut().chain(st.looks.iter_mut().flat_map(|l| &mut l.effects)) {
            hidden |= std::mem::take(&mut e.visible);
        }
        let paints = StylePaints {
            gradients: &self.gradients,
            patterns: &self.pattern_tiles,
            names: &self.global_names,
            v7_patterns: &self.v7_patterns,
            brushes: &self.brush_drafts,
            kept: &self.brushes_kept.kept,
            taken: &self.brushes_kept.taken,
            sections: &self.brush_art,
            art: &self.brushes_kept.art,
            arrowheads: &self.arrowheads,
            copies: None,
            space,
            turn: self.turned.filter(|(id, _)| *id == object.id).map_or(0.0, |(_, turn)| turn),
            framed: false,
        };
        let Some(appearance) = unmatched_appearance(object, &st, &paints) else {
            return self.warn(super::types::APPEARANCE_LEFT_OUT);
        };
        paints.take_brushes(Some(&st));
        let mut appearance = at_document_scale(appearance, space, self.symbols_own_size);
        // A style of effects alone leaves the object the paint it is written with.
        if appearance.items.is_empty() {
            appearance.items.clone_from(&object.appearance.items);
        }
        self.style_room.hold(parts);
        object.appearance = appearance.into();
        let id = object.id;
        self.apply_style_transparency(st.transparency, st.transparency_knockout_shape);
        // An object whose effects aren't all as its style has them isn't linked to that style.
        if left_out {
            self.warn(super::types::APPEARANCE_LEFT_OUT);
        } else if !hidden && self.style_links.len() < self.node_room.most {
            self.style_links.push((id, style.to_string()));
        }
    }

    /// Set the last object's transparency from its style.
    fn apply_style_transparency(&mut self, transparency: Option<ReadTransparency>, knockout_shape: bool) {
        if let Some((opacity, blend, isolate, knockout)) = transparency
            && let Some(object) = self.frames.last_mut().and_then(|f| f.children.last_mut())
        {
            (object.opacity, object.blend, object.isolate, object.knockout, object.knockout_shape) =
                (opacity, blend, isolate, knockout, knockout_shape);
            let id = object.id;
            self.replace_paths_transparency(id);
        }
    }

    /// The places in the open container of the object read last, written on `%_` lines, and of its drawn look, with
    /// `slots` text slots between them, or `None` when they aren't an object and its look.
    fn object_and_look(&self, slots: usize, hidden: bool) -> Option<(usize, usize)> {
        let children = &self.frames.last()?.children;
        let at = children.len().checked_sub(1)?;
        let at_look = at.checked_sub(1)?.checked_sub(slots)?;
        let (object, look) = (children.get(at)?, children.get(at_look)?);
        let is_object = self.hidden_ids.contains(&object.id) && !self.legacy_left_out.contains(&object.id);
        // Type stays over its look, so a box that the page's art takes the place of isn't one for it.
        let is_look = self.can_be_look(look, hidden) && (draws_as_look(look) || slot_of(object.name.as_deref()).is_none());
        (is_object && is_look).then_some((at, at_look))
    }

    /// Can `look` be the drawn look of the object after it, on `%_` lines too or not (`hidden`)?
    pub(super) fn can_be_look(&self, look: &Node, hidden: bool) -> bool {
        self.is_drawn_art(look, hidden) && !self.text_looks.contains_key(&look.id)
    }

    /// Is `n`, on `%_` lines or not (`hidden`), drawn art as a look is ([`draws_as_look`]), or the box of an image that
    /// isn't read ([`Self::is_unread_box`])? Text of an older format version with no art isn't: it leaves the document.
    fn is_drawn_art(&self, n: &Node, hidden: bool) -> bool {
        self.hidden_ids.contains(&n.id) == hidden && !self.legacy_left_out.contains(&n.id) && (draws_as_look(n) || self.is_unread_box(n))
    }

    /// A style marker comes after text of an older format version with no art: its drawn look, before it, stays for it.
    fn keep_old_texts_look(&mut self, hidden: bool) {
        let Some([.., look, text]) = self.frames.last().map(|f| f.children.as_slice()) else { return };
        let (text, has_look) = (text.id, self.can_be_look(look, hidden));
        if has_look && self.legacy_left_out.contains(&text) {
            self.leave_to_drawn_art(text);
        }
    }

    /// How many fills, strokes and effects the art style `style` has, counted as read for one more object: 0
    /// for one that the file doesn't define, and `None`, with a note, without room for it
    /// ([`Self::style_room`]).
    fn style_parts(&mut self, style: &str) -> Option<usize> {
        let parts = self.styles.get(style).map_or(0, crate::import::ai::style::ArtStyle::parts);
        if !self.style_room.read(parts) {
            self.warn(super::types::STYLES_PAST_LIMIT);
            return None;
        }
        Some(parts)
    }

    /// How many times as large the caller may still draw the effects that are read at the file's size.
    /// The art of a pattern or a brush isn't scaled itself: the paint or the stroke places it at the
    /// document's size, its effects drawn at the size they have in the file.
    fn effects_still_scaled(&self) -> f64 {
        if self.pattern.is_some() { 1.0 } else { self.outlines.scale }
    }

    /// An object's own state block ends `6 () XW` (a layer's `7 () XW`): an `Xy` before it isn't the layer's.
    fn end_object_state(&mut self, code: f64) {
        if code == 6.0 {
            self.layer_state = None;
        }
    }

    /// `n (style) XW` after an object: `1 (style)` after the object written on `%_` lines, its
    /// drawn look before it (all on `%_` lines inside another such object), and `0 (style)` after one
    /// without a drawn look ([`Self::style_without_look`]). Other markers end what follows an object.
    pub(super) fn style_marker(&mut self, vals: &[V], hidden: bool) {
        use crate::import::ai::style::ArtStyle;
        let code = Self::nums(vals).last().copied().unwrap_or(f64::NAN);
        let without_look = matches!(vals, [.., V::Num(0.0), V::Str(_) | V::Name(_)]);
        let style = vals.iter().rev().find_map(|v| self.names.text(v)).unwrap_or_default();
        // After an object that isn't read, the last object in this container isn't the one that the marker is for.
        let for_unread = self.ends_unread_copy(code == 1.0 && !style.is_empty(), hidden);
        // A plugin's `XP` comes between an envelope's or a blend's art and its style, and an envelope of
        // type has its text slots, hidden, between its look and its art.
        let (object_read, ended) = (self.after_object && !for_unread, self.plugin_ended.take());
        self.set_after_object(false);
        let last = self.frames.last().and_then(|f| f.children.last()).map(|n| n.id);
        let art = ended.filter(|(id, _)| last == Some(*id)).map(|(_, ended)| self.plugin_art(ended, code == 1.0 && !style.is_empty(), hidden));
        let after = art.map_or(object_read || ended.is_some(), |art| art.is_some());
        let art = art.flatten();
        let (slots, unsure) = art.unwrap_or_default();
        self.end_object_state(code);
        self.put_compound_back(after && code == 1.0);
        let (type_copies, drawn_type) = if after { self.take_look_type(code, hidden) } else { (0, None) };
        // That look draws the frame too, where it shows ([`Reader::text_frame`]): the frame is painted
        // only where the style takes the look's place.
        let drawn_frame = drawn_type.and_then(|id| self.painted_frames.remove(&id).map(|frame| (id, frame)));
        if code != 1.0 || style.is_empty() || !after {
            if without_look && !style.is_empty() && object_read && ended.is_none() && type_copies == 0 {
                self.style_without_look(&style);
            }
            return;
        }
        // A styled blend of type doesn't wait for it: its own art would lie between its look and
        // its steps.
        self.drop_styled_waiting_blend();
        let space = self.space();
        self.note_brushes_kept();
        let pages = self.pages_in_doc();
        // Only masks in the layers' art keep looks for the page comparison. Masks in symbols,
        // patterns and brushes are read by sub-readers.
        let in_mask = self.subreader_depth == 0 && self.in_mask();
        let containers_show = self.containers_show();
        let still = self.effects_still_scaled();
        let in_compound = self.in_compound();
        // The art of an opacity mask is on `%_` lines too.
        let stands_for_part = in_compound && (!hidden || self.in_mask());
        // Keep the parts' looks for the compound path. In masks compared with the page they are
        // kept with the other mask objects' looks.
        let is_part = stands_for_part && !in_mask;
        // An open object around this one that comes in as the page's art, for something in it that
        // isn't read: the drawn look can hold that ([`Reader::mark_unread`]).
        let unread_around = self.top_object().and_then(|i| self.frames.get(i)).is_some_and(|f| !f.unread.is_empty());
        let Some((at, at_look)) = self.object_and_look(slots, hidden) else { return self.keep_old_texts_look(hidden) };
        // Without room for the style the object keeps its drawn look, as it does with a style that isn't read.
        let parts = self.style_parts(&style);
        let Some(f) = self.frames.last_mut() else { return };
        let (Some(object), Some(look)) = (f.children.get(at), f.children.get(at_look)) else { return };
        // A stroke whose widths are one centered array, on an object other than type whose look draws
        // something: the look is checked below. The look stays without a check on anything but a path
        // or a compound path, in a brush's art, and once no check is left of those the object takes.
        let named = self.styles.get(&style).filter(|_| parts.is_some());
        let varies = named.is_some_and(|st| st.centered) && slot_of(object.name.as_deref()).is_none();
        let (ids, states) = ((&self.hidden_ids, &self.kept_type), (&self.own_states, &self.joined_hidden));
        let centered = varies && draws_once_shown(look, hidden, ids, states);
        // Such a stroke's look that draws nothing but copies read from `%_` lines: an empty group,
        // with nothing to check the stroke against.
        let copies_only = varies && !centered && !hidden && matches!(look.kind, NodeKind::Group { .. });
        let drawn = copies_only.then(|| emptied(look));
        let look = drawn.as_ref().unwrap_or(look);
        // With pen samples, keep the drawn look if a Calligraphic setting varies with the pen
        // or an Art brush has two different pen widths and follows no width profile.
        let sampled = self.pen_samples.contains(&object.id);
        let checks = (self.dash_checks, self.move_checks);
        let unchecked = centered && !named.is_some_and(|st| can_check_widths(object, st, self.in_brush_art, checks));
        // An envelope of type is the group of its drawn art until its type is laid out, and then takes
        // the art's appearance: a style that an envelope doesn't take isn't read on that group either.
        // It isn't the last that waits when its opacity mask holds others, and one whose type isn't laid
        // out doesn't wait: its text slots tell.
        let of_type = slots > 0 || self.typed_envelopes.iter().any(|e| e.drawn == object.id);
        let keeps_look = unchecked || unsure || unresolved_instance(object, self.symbol.is_some());
        // One path as an envelope's drawn art would lose its own paint to a style without any.
        let one_path = art.is_some() && is_outline(object);
        let unpainted = |st: &ArtStyle| one_path && st.items.is_empty();
        let reads = |st: &&ArtStyle| !(keeps_look || unpainted(st) || sampled && follows_pen(st) || of_type && !st.reads_on_envelopes());
        // A group with drawn looks put back in it is checked against its own look below.
        let mut put_back = (named.filter(|st| !moves_with(object, st)))
            .and_then(|st| with_member_looks(&mut self.member_looks, object, look, st, self.in_brush_art));
        let turn = self.turned.filter(|(id, _)| *id == object.id).map_or(0.0, |(_, turn)| turn);
        // In a brush's art, a path or compound path with a Warp or with an effect on a fill or stroke,
        // shown or hidden, keeps its look too: an Art brush bends no art with an effect.
        let live = |st: &ArtStyle| !(self.in_brush_art && (warps_path(object, st) || has_row_effects(object, st)));
        let paints = StylePaints {
            gradients: &self.gradients,
            patterns: &self.pattern_tiles,
            names: &self.global_names,
            v7_patterns: &self.v7_patterns,
            brushes: &self.brush_drafts,
            kept: &self.brushes_kept.kept,
            taken: &self.brushes_kept.taken,
            sections: &self.brush_art,
            art: &self.brushes_kept.art,
            arrowheads: &self.arrowheads,
            // Inside a copy on `%_` lines everything is, so nothing tells the look's own copies apart.
            copies: (!hidden).then_some(&self.hidden_ids),
            space,
            turn,
            framed: drawn_frame.is_some(),
        };
        let missing = self.missing_in.get(&object.id).map(|lacks| lacks.missing).unwrap_or_default();
        let whole = |st: &ArtStyle| !paints_partly(object, st, &self.partly_read) && draws_without(object, st, missing, look, &self.partly_read);
        let read = named.filter(reads).filter(|st| live(st) && whole(st));
        // A drawn look with something in it that isn't read stays, whatever the style: the page's art
        // comes in in place of the look, and without it the layers can't be used.
        let unread = self.unread.any_in(look);
        let own_size = self.symbols_own_size;
        let (look_comparisons, outlines) = (&mut self.look_comparisons, &mut self.outlines);
        let mut painted = |object: &Node| {
            let st = read?;
            let appearance =
                styled(object, look, st, &paints, outlines).filter(|_| shaded_as_look(object, look, st, &paints, paints.copies, look_comparisons));
            appearance.filter(|_| !unread).map(|appearance| at_document_scale(appearance, space, own_size)).filter(|appearance| {
                let in_range = slot_of(object.name.as_deref()).is_some() || effect_lengths_in_range(appearance, still);
                in_range && rasterize_fits(object, appearance, still)
            })
        };
        let mut appearance = painted(put_back.as_ref().map_or(object, |p| &p.group));
        // An object whose effect moves an opacity mask, gradients, patterns or other effects along with
        // its outline is compared with its drawn look, its dashes, centered widths and copies included,
        // within checks of its own ([`crate::import::ai::MAX_MOVE_CHECKS`]). In a brush's art it keeps
        // its drawn look, which the brush may bend: it bends no art with a mask or effects
        // ([`super::super::brush::art_bends`]). A group that draws unlike its look is read with the
        // drawn looks of its members where it draws as its look with them.
        let more = put_back.is_none()
            && appearance.as_ref().is_some_and(|ap| {
                !is_reshaped_image(object, ap) && (moves_more(object, ap) || scales_retained_members(object, ap, &self.inner_looks))
            });
        if more {
            let layer = self.doc.alloc_id();
            let shared = Shared { patterns: &self.doc.patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
            let none = HashSet::new();
            if let Some(ap) = appearance.as_mut().filter(|_| !self.in_brush_art && self.move_checks > 0) {
                measure_with_strokes(object, ap, look, if hidden { &none } else { &self.hidden_ids }, &mut self.look_pairs);
            }
            let checks = (&mut self.move_checks, &mut self.copy_checks, &mut self.envelope_spent.work);
            appearance = appearance
                .filter(|ap| !self.in_brush_art && moved_as_look(object, ap, (look, hidden), centered, (ids, states), (layer, &shared), checks));
            if appearance.is_none() {
                put_back = read.and_then(|st| with_member_looks(&mut self.member_looks, object, look, st, self.in_brush_art));
                appearance = put_back.as_ref().and_then(|p| painted(&p.group));
            }
        }
        let moved = more && put_back.is_none();
        let object = put_back.as_ref().map_or(object, |p| &p.group);
        self.outlines.object_done(hidden);
        // A group with drawn looks put back in it is read only where it draws as its own drawn look:
        // the file can draw its effect unlike VectorCraft's on outlines. The check is paid for in
        // [`super::member_looks::MAX_WORK`], and its Transform's copies in
        // [`crate::import::ai::CopyChecks`].
        let appearance = appearance.filter(|ap| {
            put_back.as_ref().is_none_or(|p| {
                !unread_around
                    && take_checks(object, ap, false, &mut self.dash_checks, &mut self.copy_checks)
                    && put_back_alike(p, ap, look, ids, states, hidden, (self.doc.alloc_id(), self.styles_ppi, &mut self.envelope_spent.work))
            })
        });
        // So is a group whose own fills and strokes paint what is checked ([`Outline::Checked`]), such
        // as a live blend, within [`super::member_looks::MAX_PAINT_WORK`]. An envelope's drawn art can
        // take its place again, so the group must draw the same with that too. Aligned dashes need a
        // check of their own below, so without one left nothing is drawn here. A Transform's
        // copies aren't within this limit: a group that makes some keeps its look.
        let mut painted_over = false;
        let appearance = appearance.filter(|ap| {
            let none = HashSet::new();
            let copies = if hidden { &none } else { &self.hidden_ids };
            let shown = read.filter(|st| !st.items.is_empty()).and_then(|_| group_as_shown(object, look, states, copies));
            let Some(group) = shown else { return true };
            painted_over = true;
            let no_check = makes_copies(object, ap) || (aligns_dashes(ap) && self.dash_checks == 0);
            if no_check || unread_around || self.in_brush_art || !comparable_with(&group, look, hidden, &self.hidden_ids) {
                return false;
            }
            let layer = self.doc.alloc_id();
            let shared = Shared { patterns: &self.doc.patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
            let (looks, work) = (&mut self.member_looks, &mut self.envelope_spent.work);
            let mut alike =
                |group: &Node| looks.can_compare(group, look) && painted_alike(group, ap, look, ids, states, hidden, (layer, &shared), work);
            let mut drawn = group.clone();
            alike(&group) && (!draw_envelopes(&mut drawn, &self.envelopes_drawn) || alike(&drawn))
        });
        // An image with Warps or Transforms is the object only where it draws with them as its
        // drawn look, with the last copy of a Transform showing, and while the import has the checks
        // left for it (`image_look`'s `checks_needed`); otherwise its drawn look stays. Neither side
        // of the comparison has the image's opacity mask or its shadows, glows, feathers and blurs.
        // When the look can hold those effects as images ([`image_with_shadows`]), the full image is
        // compared over a filled area first to check blending. The comparison on its own and on the
        // page follows only if the backdrop comparison passes.
        // `image_look`'s `blurs_follow` tells whether a blur before a Transform draws in the file's
        // order. Warps and Transforms don't bend or move an opacity
        // mask, so an image whose own alpha channel became one keeps its look with them. A path or
        // compound path with a Warp that shows, or with an effect that shows and reshapes a fill or stroke,
        // is compared the same way, with all its effects and without its opacity mask, and takes one check
        // however many of them it has, one of those for dashes too when it shows aligned dashes, and one of
        // [`crate::import::ai::CopyChecks`] when a Transform of a fill or stroke makes copies, all of which
        // the look has to hold ([`holds_row_copies`]).
        // A stroke with dashes aligned to corners and path ends, whose fitting is VectorCraft's own, is
        // compared with its drawn look too, within checks of its own
        // ([`crate::import::ai::MAX_DASH_CHECKS`]) and without weighing the page: outside opacity
        // masks, the envelopes' checks and share of the page check stay theirs alone. Type with such
        // dashes waits over its drawn look until it is laid out
        // ([`crate::import::ai::envelope::WarpedType::settle_dashed`]), and so does type with an Art
        // brush on a stroke that shows, within checks of its own
        // ([`crate::import::ai::brushed_type`]). A stroke with one centered
        // width array, whose widths between its points are VectorCraft's own, takes one of the same
        // checks, where the comparison is fine enough to show its widths ([`varied_stroke`]). An
        // object other than type or an image whose Transform makes copies is checked the same way, within
        // [`crate::import::ai::CopyChecks`]; with such a stroke, it takes a check of each kind for its
        // one comparison.
        // In an opacity mask of the layers' art, all of these and the groups checked above wait until
        // the layers are read. Only then is it known whether the mask shows. A mask that shows uses
        // the page's share of the checks ([`crate::import::ai::envelope::WarpedType::settle_masked`]).
        // A stroke with a brush at settings of its own, a width that varies or art scaled
        // proportionately, one with an Art brush under effects, and one with another brush under Zig Zag or
        // Pucker & Bloat, is compared as the pieces its brush draws along the outline that the effects
        // leave ([`brushed_as_look`]), within checks of its own ([`super::super::brush::ChecksLeft`]), and
        // does not wait in a mask. So is one with any brush that shows, under a Transform that makes
        // copies. In a mask, in a compound path and in a brush's art such a stroke keeps its look.
        let compares_brushes = !(in_mask || is_part || self.in_brush_art);
        let waits = slot_of(object.name.as_deref()).is_some() && !moved;
        let kept = &self.brushes_kept.kept;
        let (dashed, appearance) = if waits { waiting_type(appearance, &self.brush_drafts, kept) } else { (None, appearance) };
        let appearance = match appearance {
            // Compared above.
            Some(ap) if moved => Some(ap),
            Some(mut ap) if is_reshaped_image(object, &ap) || is_reshaped_path(object, &ap) => {
                let none = HashSet::new();
                if self.envelope_checks > 0 {
                    measure_with_strokes(object, &mut ap, look, if hidden { &none } else { &self.hidden_ids }, &mut self.look_pairs);
                }
                let compared = compared_art(object, &ap, look, self.alpha_masked.contains(&object.id));
                let fitted = shows_aligned_dashes(&ap);
                let compared = compared.filter(|(_, needed)| self.envelope_checks >= *needed && (!fitted || self.dash_checks > 0));
                let compared = compared.filter(|_| !crate::import::ai::envelope::draws_copies_of_rows(&ap) || self.copy_checks.take(object, &ap));
                let compared = compared.filter(|_| holds_row_copies(object, &ap, (look, hidden), (ids, states)));
                let alike = compared.is_some_and(|(bare, needed)| {
                    self.envelope_checks -= needed;
                    if fitted {
                        take_dash_check(&mut self.dash_checks);
                    }
                    let layer = self.doc.alloc_id();
                    let backdrop = [self.doc.alloc_id(), self.doc.alloc_id()];
                    let shared = Shared { patterns: &self.doc.patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
                    let shown = !hidden && !in_mask && object.visible && look.visible;
                    let on: &[Rect] = if shown { &pages } else { &[] };
                    let alike = |art: &Node, spent: &mut Spent| {
                        within_shares(object, spent, |spent| {
                            look_alike(art, &art.appearance, look, None, ids, states, hidden, layer, &shared, on, spent)
                        })
                    };
                    if alike(&bare, &mut self.envelope_spent) {
                        return true;
                    }
                    let needed = needed.saturating_mul(2);
                    let whole = image_with_shadows(object, &ap).filter(|_| self.envelope_checks >= needed);
                    let Some(whole) = whole else { return false };
                    self.envelope_checks -= needed;
                    let (live, plain) = to_compare(&whole, &whole.appearance, look, ids, states, hidden);
                    let matches =
                        crate::import::ai::envelope::alike_over_backdrop(&live, &plain, (layer, backdrop), &shared, &mut self.envelope_spent)
                            && alike(&whole, &mut self.envelope_spent);
                    if matches {
                        self.shadows_in_look.insert(object.id);
                    }
                    matches
                });
                alike.then_some(ap)
            }
            Some(ap)
                if centered
                    || aligns_dashes(&ap)
                    || (makes_copies(object, &ap) && put_back.is_none() && !(compares_brushes && copies_brushes(object, &ap))) =>
            {
                let varied = centered.then(|| varied_stroke(object, &ap)).flatten();
                let checked = varied.is_some() == centered
                    && take_checks(object, &ap, centered || aligns_dashes(&ap), &mut self.dash_checks, &mut self.copy_checks);
                let alike = checked && {
                    let layer = self.doc.alloc_id();
                    let shared = Shared { patterns: &self.doc.patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
                    let mut spent = Spent::with_work(self.envelope_spent.work);
                    let alike = look_alike(object, &ap, look, varied.as_ref(), ids, states, hidden, layer, &shared, &[], &mut spent);
                    self.envelope_spent.work = spent.work;
                    alike
                };
                alike.then_some(ap)
            }
            Some(ap) if brushes_apart(object, &ap, |name| paints.brush(name), &self.brushes_kept.art) => {
                // The pieces that the brush draws take the ids after the layer's.
                let backdrop = [self.doc.alloc_id(), self.doc.alloc_id()];
                let layer = self.doc.alloc_id();
                let shared = Shared { patterns: &self.doc.patterns, images: &self.doc.images, brushes: &[], ppi: self.styles_ppi };
                let left = (&mut self.brush_checks, &mut self.envelope_spent.work);
                let alike = brushed_as_look((object, look, hidden), &ap, &paints, (ids, states), ((layer, backdrop), &shared), left);
                alike.then_some(ap)
            }
            other => other,
        };
        let is_text = slot_of(object.name.as_deref()).is_some();
        let compared = put_back.is_some() || moved || painted_over || centered;
        let apart = appearance.as_ref().is_some_and(|ap| compared || draws_apart(object, ap));
        let (waits, part_waits) = (in_mask && apart, is_part && apart && !holds_type(look) && !masks_with_text_slot(look, 0));
        // A look with type of its own can't be kept aside, as its type is filled in where the look is, nor
        // can one that the looks of the objects in it can't be put back in or that there is no room for
        // ([`takes_room`]): it stays in the object's place, and the note counts it.
        let look_stays = waits
            && (holds_type(look) || masks_with_text_slot(look, 0) || !takes_room(look, &self.masked_looks, &mut self.looks_room, &self.alpha_masked));
        self.drawn_looks += usize::from(look_stays && hidden);
        let appearance = appearance.filter(|_| !look_stays);
        slots_before_look(f.children.get_mut(at_look..at).unwrap_or_default(), (!hidden).then_some(&mut self.kept_type));
        let take_overprint = |appearance: &mut Appearance| {
            for (item, look) in appearance.items.iter_mut().zip(read.into_iter().flat_map(|st| &st.looks)) {
                *item.overprint_mut() = look.overprint;
            }
        };
        let dashed = dashed.map(|(mut ap, brushed)| {
            take_overprint(&mut ap);
            (ap, brushed)
        });
        if let Some(mut appearance) = appearance {
            paints.take_brushes(read);
            self.painted_frames.extend(drawn_frame);
            let Some(object) = f.children.pop() else { return };
            // The look goes, and the blends in it that wait for their type with it.
            drop_waiting_blends_in_last(f, &mut self.typed_blends, &mut self.blend_art, &self.legacy_left_out);
            let Some(at) = f.children.len().checked_sub(1) else { return };
            let look = super::containers::remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
            let look_id = look.id;
            let mut object = put_back.map_or(object, |p| {
                // What was found out about the group is about the drawn looks it held.
                self.unread.forget(&p.group);
                self.blend_art.forget(&p.group);
                p.group
            });
            // A look in a hidden layer or group draws nothing on the page, and one at 0% opacity shows
            // nothing that could draw apart from it.
            let look_shows = containers_show && !hidden && look.visible && look.opacity > 0.0;
            let left_out = crate::import::ai::envelope::shown_bounds(&look, None).filter(|_| look_shows && object.visible);
            self.restyled.extend(left_out.map(|b| (object.id, b)));
            note_instance(&mut self.restyled_instances, &object, &look, look_shows);
            // Warped type is checked against its look once it is laid out. The look stands in for
            // the type only when it holds all that the object draws: not when it draws nothing or
            // draws type of its own, in its opacity masks too.
            if slot_of(object.name.as_deref()).is_some()
                && crate::import::ai::envelope::warps(&appearance)
                && self.warped_type.len() < self.node_room.most
            {
                let mut saved = with_looks_in_room(look.clone(), &self.masked_looks, &mut self.looks_room, &self.alpha_masked);
                // When the object itself is on `%_` lines, every child of its look is too, so the
                // look's own copies can't be told apart from the rest.
                if !hidden {
                    strip(&mut saved, &self.hidden_ids, &self.kept_type);
                }
                let typed = type_copies > 0 || holds_type(&saved) || masks_with_text_slot(&saved, 0);
                if !typed && saved.visual_bounds().is_some() && draws_art(&saved, 0) {
                    take_attributes(&mut saved, &object);
                    self.warped_slots.insert(object.id, self.warped_type.len());
                    self.warped_type.push(crate::import::ai::envelope::WarpedLook { slot: object.id, look: saved, left_out });
                }
            }
            // The drawn look checks are complete, so the object can take its style's overprint.
            take_overprint(&mut appearance);
            self.style_room.hold(parts.unwrap_or_default());
            object.appearance = appearance.into();
            // The object's transparency is written on its look, after the look's group ends.
            (object.opacity, object.blend, object.isolate, object.knockout, object.knockout_shape) =
                (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape);
            // A compound path with a style of its own isn't compared with the looks of its parts.
            self.masked_looks.remove(&object.id);
            self.part_looks.remove(&object.id);
            let (copies, states) = ((&self.hidden_ids, &self.kept_type), (&self.own_states, &self.joined_hidden));
            if waits {
                let look = waiting_look(&look, &object, (!hidden).then_some(copies), states, &self.masked_looks, &self.alpha_masked);
                self.masked_looks.insert(object.id, look);
            }
            style_drawn_envelope(&mut self.envelopes_drawn, &object);
            self.part_looks.extend(part_waits.then(|| {
                let none_waiting = std::collections::BTreeMap::new();
                let look = waiting_look(&look, &object, (!hidden).then_some(copies), states, &none_waiting, &self.alpha_masked);
                (object.id, PartLook { look, boxes: left_out.map(|b| (object.id, b)).into_iter().collect() })
            }));
            // Now the object itself, not a copy an enclosing look's `strip` would remove, and so is
            // what it holds.
            self.hidden_ids.remove(&object.id);
            if !hidden {
                keep_contents(&object, &mut self.hidden_ids, &mut self.kept_type);
                self.drawn_looks += looks_inside(&object, &self.inner_looks) + self.member_looks.put_in(&object);
            } else {
                // It can be a member of a group whose style is still to come.
                self.member_looks.keep(&object, look);
            }
            // Linked to the style when the style list has its name ([`Reader::finish`]).
            if self.style_links.len() < self.node_room.most {
                self.style_links.push((object.id, style.clone()));
            }
            let id = object.id;
            f.children.push(object);
            self.replace_paths_transparency(id);
            // The style gives the object what it lacked, and the look goes with what that lacked.
            self.uncount_missing(id);
            self.uncount_missing(look_id);
            return;
        }
        let Some(mut object) = f.children.pop() else { return };
        self.drop_styled_blends((!is_text).then_some(&mut object), hidden);
        let nesting = self.nesting();
        let Some(f) = self.frames.last_mut() else { return };
        // The look stands for an object other than type, which goes.
        f.wraps.forget_from(f.children.len() + usize::from(is_text));
        let clips = f.clips.last() == Some(&f.children.len());
        let Some(look) = f.children.last_mut() else { return };
        // As in [`Self::skip_if`].
        self.skipped += usize::from(look.visible || object.visible || in_compound);
        // Inside a copy on `%_` lines everything is, so nothing tells the look's own copies apart.
        if !hidden {
            strip(look, &self.hidden_ids, &self.kept_type);
            self.blend_art.forget(look);
            self.unread.forget(look);
            // The type stays too when the look of an object around it is stripped.
            if is_text {
                self.kept_type.insert(object.id);
            }
        }
        if is_text {
            // A text object stays the type it is: over what else its look draws, or in place of a
            // look that was only its type. Its transparency is written on its look.
            let empty = look.children().is_some_and(|c| c.is_empty());
            // A look that draws has the frame already (`drawn_frame` above). One that draws nothing leaves the
            // object its frame's paint. Type that an outer look draws keeps none of its own.
            if super::is_look_slot(object.name.as_deref()) {
                self.painted_frames.remove(&object.id);
            }
            show_look_members(look, &self.own_states, &self.joined_hidden);
            // The copies of the type its look drew went. One copy beside other art is the
            // characters themselves, under the style's drawing that stays; more copies, or a look
            // that draws nothing else (the groups the copy was in may stay, empty) and shows no
            // other type, carried the style's fills, strokes or effects, now left out. Which type
            // comes in is known once the slots are filled: an object around this one may still go
            // or stay, and a slot's story may be missing.
            let lost = type_copies > 1 || (type_copies == 1 && !draws_shown(look));
            self.type_left_plain.extend(lost.then(|| (object.id, type_beside(look, type_copies, &mut self.type_beside))));
            // As many wait as there are checks left, those that later take none among them.
            let dashed = dashed.filter(|(_, brushed)| check_left_for(&self.dashed_type, *brushed, self.dash_checks));
            let waiting = dashed.and_then(|(ap, brushed)| dashed_look(&object, look, ap, type_copies, style, brushed));
            // Its appearance is held until it is compared.
            self.style_room.hold(waiting.as_ref().and(parts).unwrap_or_default());
            self.dashed_type.extend(waiting);
            // Type used as a clipping path keeps its own mask. When the clipping group has no path,
            // the last type can clip if its look and type do not need to composite together.
            // The mask also stays on the type if sharing it exceeds the depth limit.
            let mask = mask_for_look(look, &object, &self.alpha_masked)
                .filter(|m| !m.disabled && !empty && !clips && nesting + 1 + depth(look).max(depth(&m.art)) <= vectorcraft_doc::MAX_DEPTH);
            if empty || (is_opaque(look) && mask.is_none()) {
                (object.opacity, object.blend, object.isolate, object.knockout, object.knockout_shape) =
                    (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape);
                // The look shows and locks as its object does, wherever the file writes the object's state.
                (look.visible, look.locked) = (object.visible, object.locked);
                self.looks_beside.insert(object.id, look.id);
                if empty && let Some(at) = f.children.len().checked_sub(1) {
                    super::containers::remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
                }
                f.children.push(object);
                return;
            }
            let Some(look) = f.children.pop() else { return };
            let slot = object.id;
            let group = look_and_type(self.doc.alloc_id(), look, object, mask);
            self.text_looks.insert(group.id, slot);
            // The group shows as the type does, by the type's own state too.
            let own = self.own_states.get(&slot).map(|own| (group.id, *own));
            self.own_states.extend(own);
            if let Some(f) = self.frames.last_mut() {
                f.children.push(group);
                f.wraps.unplace(f.children.len());
            }
            return;
        }
        if let Some(st) = self.styles.get(&style) {
            hide_copies(look, &object, st.copied, &self.own_states, &self.joined_hidden);
        }
        show_look_members(look, &self.own_states, &self.joined_hidden);
        if object.locked && look.locked {
            remove_inherited_look_locks(look, &self.lock_origins);
        }
        let name = super::trace::look_name(&object, &mut self.trace_name).or(look.name.take());
        self.lock_origins.replace(look.id, &object);
        stand_for(look, &object);
        look.name = name;
        super::perspective::take_plane(look, &object);
        take_object_mask(look, &object, &self.alpha_masked);
        self.drawn_parts.extend(stands_for_part.then_some(look.id));
        if hidden {
            // One that stays in an opacity mask is counted already.
            if !look_stays {
                self.inner_looks.insert(look.id);
            }
        } else {
            self.drawn_looks += 1;
        }
        self.leave_to_drawn_art(object.id);
        self.note_object_wrap();
        self.leave_type_hidden(object.id);
    }

    /// The envelope of type whose drawn art is `drawn`, if one is, can't be made without that art: its
    /// type stays, hidden.
    fn leave_type_hidden(&mut self, drawn: NodeId) {
        if let Some(at) = self.typed_envelopes.iter().rposition(|e| e.drawn == drawn) {
            self.typed_envelopes.remove(at);
            self.warn(crate::import::ai::envelope::TYPE_DRAWN);
        }
    }

    /// What a style marker after the `XP` that `ended` a plugin's object finds before it: how many text
    /// slots are between the object, the last in this container, and its drawn look, and whether the
    /// object may not draw all that its look does. `None` when the marker isn't one of an object with
    /// a look. A blend's own art goes only for a marker that names a style (`styled`).
    fn plugin_art(&mut self, ended: PluginEnded, styled: bool, hidden: bool) -> Option<(usize, bool)> {
        match ended {
            PluginEnded::Envelope(slots) => Some((slots, false)),
            // Its steps aren't a group: the style's fills and strokes would take the place of theirs.
            PluginEnded::Blend { own_art_out: true } => styled.then_some((0, true)),
            PluginEnded::Blend { own_art_out: false } if styled => Some((0, self.unread_blend_alone(hidden)?)),
            PluginEnded::Blend { .. } => None,
        }
    }

    /// Take the own art of a styled blend that wasn't made live out from between its drawn look and
    /// its drawn steps, the last object in this container, with the note. The own art is the group on
    /// `%_` lines that names key objects or a spine or, after a look on plain lines, the one group on
    /// `%_` lines between the look and the last object. Returns whether the last object is, or may be,
    /// itself the own art, with no steps after it, or isn't a group of steps, so that the look stays;
    /// `None`, with nothing taken out, when it isn't clear which object is the look.
    fn unread_blend_alone(&mut self, hidden: bool) -> Option<bool> {
        let Some([before @ .., object]) = self.frames.last().map(|f| f.children.as_slice()) else { return None };
        // Only as many members are looked at as a blend that reads has keys and a spine.
        let own_art = |n: &Node| {
            let mut parts = n.children().into_iter().flatten().take(crate::import::ai::blend::MAX_KEYS + 1);
            matches!(n.kind, NodeKind::Group { .. }) && parts.any(|c| self.blend_roles.contains_key(&c.id))
        };
        let copy = |n: &Node| self.hidden_ids.contains(&n.id);
        let look = |n: Option<&Node>| n.filter(|n| !own_art(n) && self.is_drawn_art(n, hidden)).map(|n| (n.visible, n.locked));
        let (last, rest) = before.split_last()?;
        if !copy(object) {
            return None;
        }
        // On `%_` lines all of it is, and a group that names no part can be the look or the own art.
        let own = copy(last) && (own_art(last) || (!hidden && matches!(last.kind, NodeKind::Group { clip: false, .. })));
        let named = own_art(object);
        if hidden && !own && !named {
            return None;
        }
        let steps = own && !named;
        let group = matches!(object.kind, NodeKind::Group { clip: false, .. });
        let state = look(if steps { rest.last() } else { Some(last) })?;
        if let Some(f) = self.frames.last_mut() {
            if steps {
                let at = f.children.len().saturating_sub(2);
                let mut own = super::containers::remove_group(f, at, &mut self.wrapped_masks, &mut self.type_paints, &self.legacy_left_out);
                drop_waiting_blends(&mut own, &mut self.typed_blends, &mut self.blend_art);
                // A hidden blend's steps are hidden as one.
                if let Some(object) = f.children.last_mut() {
                    show_look_members(object, &self.own_states, &self.joined_hidden);
                }
                self.leave_to_drawn_art(own.id);
            } else if let Some(object) = f.children.last_mut() {
                // The group of the key objects isn't hidden or locked as the blend is, and its steps are.
                (object.visible, object.locked) = if named { state } else { (object.visible && state.0, object.locked || state.1) };
            }
        }
        // A brush's art read with a note isn't kept.
        if !self.in_brush_art {
            self.warn(crate::import::ai::blend::DRAWN);
        }
        Some(!steps || !group)
    }
}

/// Put the text slots of an envelope of type, which follow its drawn look in `parts`, before the look:
/// what stays of the look and the envelope follows them. The look of an object around them keeps them
/// (`kept_type`).
fn slots_before_look(parts: &mut [Node], kept_type: Option<&mut HashSet<NodeId>>) {
    let [_, slots @ ..] = &*parts else { return };
    if let Some(kept) = kept_type {
        kept.extend(slots.iter().map(|n| n.id));
    }
    parts.rotate_left(1);
}

/// The type that `look`, the drawn look of a text object, shows beside the one copy of the object's own
/// type that it had, taken off `room`. Empty when it had several of the `type_copies`. Looks inside looks
/// list the same slots again: past the room the type is kept without its list, and so is noted whatever
/// is beside it.
fn type_beside(look: &Node, type_copies: usize, room: &mut usize) -> Vec<NodeId> {
    let mut beside = vec![];
    if type_copies == 1 {
        shown_type(look, &mut beside);
    }
    let Some(left) = room.checked_sub(beside.len()) else { return vec![] };
    *room = left;
    beside
}

/// Groups the look and the type under any shared mask. The group takes the type's visibility and lock.
/// When the look has transparency, the group takes its compositing settings. Otherwise both members
/// keep the look's knockout setting.
fn look_and_type(id: NodeId, mut look: Node, mut object: Node, mask: Option<Box<vectorcraft_doc::OpacityMask>>) -> Node {
    let defaults = (1.0, BlendMode::Normal, false, Knockout::Neutral, false);
    let state = if is_opaque(&look) {
        (object.opacity, object.blend, object.isolate, object.knockout, object.knockout_shape) =
            (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape);
        defaults
    } else {
        let state = (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape);
        (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape) = defaults;
        (object.opacity, object.blend, object.isolate, object.knockout, object.knockout_shape) = defaults;
        state
    };
    if mask.is_some() {
        object.extras_mut().mask = None;
    }
    let (visible, locked) = (object.visible, object.locked);
    (look.visible, look.locked) = (true, false);
    (object.visible, object.locked) = (true, false);
    let mut group = Node::group(id, vec![Arc::new(look), Arc::new(object)]);
    (group.opacity, group.blend, group.isolate, group.knockout, group.knockout_shape) = state;
    (group.visible, group.locked) = (visible, locked);
    if mask.is_some() {
        group.extras_mut().mask = mask;
    }
    group
}

/// Does the drawn look `n` have an opacity mask that is on, on itself or on something in it that
/// shows? With `all` (a hidden look, drawn as shown) hidden objects count too. The objects in
/// `copies` don't. Deeper than [`MAX_DEPTH`] counts as yes.
fn mask_shows(n: &Node, all: bool, copies: &HashSet<NodeId>, depth: usize) -> bool {
    let drawn = |c: &Node| (all || c.visible) && !copies.contains(&c.id);
    depth > MAX_DEPTH
        || n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
        || n.children().into_iter().flatten().any(|c| drawn(c) && mask_shows(c, all, copies, depth + 1))
}

/// How many of the drawn looks `looks` are in `n`. One in another's art isn't counted again, as
/// outside such an object.
fn looks_inside(n: &Node, looks: &HashSet<NodeId>) -> usize {
    if looks.is_empty() {
        return 0;
    }
    n.children().into_iter().flatten().map(|c| if looks.contains(&c.id) { 1 } else { looks_inside(c, looks) }).sum()
}

/// Does `n` or anything shown in it (to [`MAX_DEPTH`]) paint? Any object other than a path, a
/// compound path or a group counts: it draws more than its fills and strokes.
fn draws_art(n: &Node, depth: usize) -> bool {
    depth > MAX_DEPTH
        || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
        || n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none())
        || n.children().into_iter().flatten().any(|c| c.visible && draws_art(c, depth + 1))
}

/// The appearance that type waits with to be compared with its look once it is laid out, with how
/// many of its strokes draw with an Art brush (0 for one with dashes aligned to corners alone), or
/// else the appearance it takes now. Neither when it has an Art brush and can't be compared
/// ([`crate::import::ai::brushed_type::art_strokes`]). A name is that of the first of `brushes` with
/// it that is `kept` as a brush, as [`styled`] reads it.
fn waiting_type(
    appearance: Option<Appearance>,
    brushes: &[super::super::brush::BrushDraft],
    kept: &[bool],
) -> (Option<(Appearance, usize)>, Option<Appearance>) {
    use super::super::brush::DraftKind;
    let Some(ap) = appearance else { return (None, None) };
    let named = |name: &str| brushes.iter().zip(kept).find(|(d, kept)| **kept && d.name == name);
    let art = |name: &str| named(name).is_some_and(|(d, _)| matches!(d.kind, DraftKind::Art { .. }));
    match crate::import::ai::brushed_type::art_strokes(&ap, art) {
        None => (None, None),
        Some(strokes) if !strokes.is_empty() || aligns_dashes(&ap) => (Some((ap, strokes.len())), None),
        Some(_) => (None, Some(ap)),
    }
}

/// Has the import a check left for each of the `brushed` strokes with an Art brush of type that is to
/// wait, or, with none, one of its `dash_checks`? The type in `waiting` takes its own first.
pub(super) fn check_left_for(waiting: &[crate::import::ai::envelope::DashedLook], brushed: usize, dash_checks: usize) -> bool {
    if brushed == 0 {
        return waiting.iter().filter(|d| d.brushed == 0).count() < dash_checks;
    }
    waiting.iter().map(|d| d.brushed).sum::<usize>() + brushed <= crate::import::ai::MAX_BRUSHED_TYPE
}

/// The type of slot `object` under `style`, read as `appearance`, to compare with `look` once it is
/// laid out. The look drew `type_copies` copies of its characters, no longer in it. `None` when the
/// two can't be compared: the look had more than one copy, draws nothing else or draws other type,
/// or the style paints both over and under the characters, where a copy of them was in the look
/// (what lay between isn't known). `brushed`: how many of its strokes an Art brush draws. Such type
/// waits over an empty look too, as a frame that its thread's story doesn't reach has.
fn dashed_look(
    object: &Node,
    look: &Node,
    appearance: Appearance,
    type_copies: usize,
    style: String,
    brushed: usize,
) -> Option<crate::import::ai::envelope::DashedLook> {
    let one_side = type_copies == 0 || [0, appearance.items.len()].contains(&appearance.contents_at());
    let empty = brushed > 0 && type_copies == 0 && look.children().is_some_and(|c| c.is_empty());
    if type_copies > 1 || !one_side || !empty && !draws(look, &HashSet::new()) || holds_type(look) {
        return None;
    }
    let mut styled = object.clone();
    styled.appearance = appearance.into();
    (styled.opacity, styled.blend, styled.isolate, styled.knockout, styled.knockout_shape) =
        (look.opacity, look.blend, look.isolate, look.knockout, look.knockout_shape);
    let characters = type_copies == 1;
    let look = (!empty).then_some(look.id);
    Some(crate::import::ai::envelope::DashedLook { slot: object.id, look, characters, style, styled: Arc::new(styled), brushed })
}

/// Is `n` or anything in it a text slot?
fn holds_type(n: &Node) -> bool {
    slot_of(n.name.as_deref()).is_some() || n.children().into_iter().flatten().any(|c| holds_type(c))
}

/// Add to `out` the ids of the text slots in `n` that show when `n` does: not hidden, nor fully
/// transparent. The importer checks the paints of their type, which has its characters' own once
/// the slots are filled.
fn shown_type(n: &Node, out: &mut Vec<NodeId>) {
    for c in n.children().into_iter().flatten().filter(|c| c.visible && c.opacity > 0.0) {
        if slot_of(c.name.as_deref()).is_some() {
            out.push(c.id);
        } else {
            shown_type(c, out);
        }
    }
}

/// `look` stands for `object`: it takes the object's name, visibility, lock, attributes
/// ([`take_attributes`]) and text wrap options, these unless its outline is too large for them
/// ([`Node::text_wrap_to_give`]).
pub(super) fn stand_for(look: &mut Node, object: &Node) {
    look.name = object.name.clone().or(look.name.take());
    look.visible = object.visible;
    look.locked = object.locked;
    take_attributes(look, object);
    if let Some(wrap) = object.text_wrap_to_give([&*look]) {
        look.extras_mut().wrap = Some(wrap);
    }
}

/// A locked fallback group takes the original object's lock. Its members keep only the locks
/// they acquired independently within the look.
pub(super) fn remove_inherited_look_locks(look: &mut Node, origins: &LockOrigins) {
    let Some(origin) = origins.origin(look.id) else { return };
    clear_child_locks(look, origins, origin);
}

fn clear_child_locks(parent: &mut Node, origins: &LockOrigins, origin: u64) {
    for child in parent.children_mut().into_iter().flatten() {
        if child.locked && origins.origin(child.id) != Some(origin) {
            continue;
        }
        let child = Arc::make_mut(child);
        child.locked = false;
        clear_child_locks(child, origins, origin);
    }
}

/// The note, Show Center, URL and data (object tags) of `object` stay with the `look` that stands
/// for it, in place of the look's own where the object has them.
pub(crate) fn take_attributes(look: &mut Node, object: &Node) {
    if let Some(a) = object.extras().attrs.as_deref().cloned() {
        look.edit_attrs(|l| {
            if a.show_center.is_some() {
                l.show_center = a.show_center;
            }
            if !a.url.is_empty() {
                l.url = a.url;
            }
            if !a.note.is_empty() {
                l.note = a.note;
            }
            let room = MAX_TAGS.saturating_sub(l.data.len());
            l.data.extend(a.data.into_iter().take(room));
        });
    }
}

/// The opacity mask of `object` that its drawn look `look` doesn't have and needs: none when the look has
/// its own written mask or enabled written masks cover all its pieces. The file can write the mask on the
/// object alone. Alpha channels are handled separately ([`written_mask`]).
pub(crate) fn mask_for_look(look: &Node, object: &Node, alpha_masked: &HashSet<NodeId>) -> Option<Box<vectorcraft_doc::OpacityMask>> {
    let mask = written_mask(object, alpha_masked)?;
    // A look that shows nothing is weighed by what it hides.
    let covers = |hidden: bool| covered_by_written_masks(look, alpha_masked, hidden, 0);
    let covered = written_mask(look, alpha_masked).is_some() || covers(false).or_else(|| covers(true)) == Some(true);
    (!covered).then(|| Box::new(mask.clone()))
}

/// Whether `n` has default compositing apart from any opacity mask.
pub(super) fn is_opaque(n: &Node) -> bool {
    n.opacity >= 1.0 && n.blend == BlendMode::Normal && !n.isolate && !n.knockout_shape
}

/// The opacity mask of `object` goes to its drawn look where the look needs it ([`mask_for_look`]).
fn take_object_mask(look: &mut Node, object: &Node, alpha_masked: &HashSet<NodeId>) {
    let Some(mask) = mask_for_look(look, object, alpha_masked) else { return };
    put_mask(look, mask, alpha_masked);
}

/// Apply a written mask to the alpha mask's art when the node has an alpha channel.
pub(crate) fn put_mask(look: &mut Node, mask: Box<vectorcraft_doc::OpacityMask>, alpha_masked: &HashSet<NodeId>) {
    let own_alpha = alpha_masked.contains(&look.id);
    let mut extras = look.extras_mut();
    match &mut extras.mask {
        Some(alpha) if own_alpha => Arc::make_mut(&mut alpha.art).extras_mut().mask = Some(mask),
        slot => *slot = Some(mask),
    }
}

/// The opacity mask that `n` has in the file. That of an image in `alpha_masked` is its alpha channel,
/// whose art has the file's.
fn written_mask<'a>(n: &'a Node, alpha_masked: &HashSet<NodeId>) -> Option<&'a vectorcraft_doc::OpacityMask> {
    let mask = n.extras().mask.as_deref();
    if alpha_masked.contains(&n.id) { mask?.art.extras().mask.as_deref() } else { mask }
}

/// Do enabled [`written_mask`]s cover all that `n` draws, as [`draws_art`] tells it: its own mask, or
/// those of its members? Hidden members and what is at 0% opacity count only with `hidden`, and a
/// clipping path only when it paints. `None` when nothing draws. Art deeper than [`MAX_DEPTH`] counts as covered.
fn covered_by_written_masks(n: &Node, alpha_masked: &HashSet<NodeId>, hidden: bool, depth: usize) -> Option<bool> {
    if depth > MAX_DEPTH {
        return Some(true);
    }
    let paints = !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
        || n.appearance.items.iter().any(|i| i.visible() && (hidden || i.opacity() > 0.0) && !i.paint().is_none());
    let members = n.children().into_iter().flatten().filter(|c| hidden || (c.visible && c.opacity > 0.0));
    let covered = members
        .filter_map(|c| covered_by_written_masks(c, alpha_masked, hidden, depth + 1))
        .chain(paints.then_some(false))
        .reduce(|all, one| all && one)?;
    Some(covered || written_mask(n, alpha_masked).is_some_and(|mask| !mask.disabled))
}

/// Whether `look`'s paths don't all paint the same.
pub(super) fn paints_apart(look: &Node) -> bool {
    fn leaves<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        match &n.kind {
            NodeKind::Group { children, .. } => children.iter().for_each(|c| leaves(c, out)),
            _ => out.push(n),
        }
    }
    let mut paths = vec![];
    leaves(look, &mut paths);
    // A gradient or pattern instance (`Bb … BB`) wraps only the last path of a compound path, the paths before it
    // keep the default paint: many paths alike, then one that paints with a gradient, are one compound path's
    // subpaths and its paint (see `compound`), not several paints.
    if let [rest @ .., last] = paths.as_slice()
        && rest.len() >= 2
        && rest.windows(2).all(|w| matches!(w, [a, b] if a.appearance == b.appearance))
        && last.appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. }))
        && rest.iter().all(|p| p.appearance.items.iter().all(|i| !matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. })))
    {
        return false;
    }
    paths.windows(2).any(|w| matches!(w, [a, b] if a.appearance != b.appearance))
}

pub(super) fn path_rule(n: &Node) -> FillRule {
    match &n.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => *rule,
        _ => FillRule::NonZero,
    }
}

/// The tile's art (y down from the tile's top left) → the pattern's space (`matrix`) → art space
/// → the document (`space`). The tile's lower left is the pattern's origin wherever the
/// definition drew it, as the file's PDF part tiles it. `None` when it can't be inverted.
fn pattern_xf(space: Affine, matrix: Option<Affine>, tile: Rect) -> Option<Affine> {
    Some(tile_xf(space, matrix, tile)).filter(|xf| crate::ai_ops::pattern_inverts(*xf))
}

/// [`pattern_xf`], whether or not it can be inverted.
fn tile_xf(space: Affine, matrix: Option<Affine>, tile: Rect) -> Affine {
    space * matrix.unwrap_or(Affine::IDENTITY) * FLIP * Affine::translate((0.0, -tile.height()))
}

/// Where a swatch places its pattern, whose tile is `tile`, from the `matrix` its cell in the palette
/// has in data VectorCraft wrote: the matrix moves, turns and scales the pattern in its own space (y
/// up, the tile's lower left its origin), so the identity leaves it unplaced, as a matrix that can't
/// be inverted does.
pub(super) fn swatch_xf(matrix: Affine, tile: Rect) -> Affine {
    if matrix == Affine::IDENTITY {
        return matrix;
    }
    pattern_xf(tile_xf(Affine::IDENTITY, None, tile), Some(matrix), tile).unwrap_or(Affine::IDENTITY)
}

/// What the operators `p` and `P` paint with: the patterns the file defines.
pub(super) struct FilePatterns<'a> {
    /// The tiles of the patterns read, by their names in the file.
    pub(super) tiles: &'a HashMap<String, Rect>,
    /// The names of those defined in the version 7 form.
    pub(super) v7: &'a HashSet<String>,
    pub(super) shown: &'a ShownNames,
    /// Art space → the document.
    pub(super) space: Affine,
}

impl FilePatterns<'_> {
    /// The paint `(name) x y scaleX scaleY angle reflect axis shear shearAxis [matrix]` sets, with the pattern's name in the
    /// file, read by `names`. `None` when the pattern wasn't read or its placement is out of range ([`style_pattern`]).
    pub(super) fn paint(&self, vals: &[V], names: &mut obj::Names) -> Option<(String, Paint)> {
        let name = vals.iter().find(|v| matches!(v, V::Str(_))).and_then(|v| names.paint(v, obj::ReadAs::PATTERN))?;
        let finite = |n: &[f64; 6]| paint::affine(n).is_some();
        let matrix = |v: &V| match v {
            V::Arr(a) => <[f64; 6]>::try_from(Reader::nums(a)).ok().filter(finite),
            _ => None,
        };
        let controls = vals.iter().skip_while(|v| !matches!(v, V::Str(_))).skip(1).take_while(|v| !matches!(v, V::Arr(_)));
        let controls: Vec<f64> = controls.filter_map(V::num).collect();
        let paint = style_pattern(&name, vals.iter().rev().find_map(matrix), &controls, self.tiles, self.v7, self.shown, self.space)?;
        Some((name, paint))
    }
}

/// A style's pattern (`StyleItem::Pattern`): the file's pattern `name` placed by `matrix` (its
/// space → art space; `controls` apply first for a pattern defined in the version 7 form, `v7`
/// those patterns' names) and carried into the document by `space`, with the name `names` give
/// it there. `None` when the pattern wasn't read (`tiles`: the tiles of those that were, by their
/// names in the file) or its placement is out of the range of numbers. A placement that flattens the
/// tiles, such as a matrix of zeros, is kept: the pattern then draws nothing, as in the file.
pub(super) fn style_pattern(
    name: &str,
    matrix: Option<[f64; 6]>,
    controls: &[f64],
    tiles: &HashMap<String, Rect>,
    v7: &HashSet<String>,
    names: &ShownNames,
    space: Affine,
) -> Option<Paint> {
    carried_pattern(name, matrix, controls, tiles, v7, names, space)
        .filter(|p| matches!(p, Paint::Pattern { xf, .. } if crate::import::ate::pattern_places(xf) || (xf.is_finite() && xf.determinant() == 0.0)))
}

/// [`style_pattern`] carried into `space`, whether or not it places there: type's patterns are read
/// into art space, and whether one places is known where the type is (`ate`'s `char_style`).
pub(super) fn carried_pattern(
    name: &str,
    matrix: Option<[f64; 6]>,
    controls: &[f64],
    tiles: &HashMap<String, Rect>,
    v7: &HashSet<String>,
    names: &ShownNames,
    space: Affine,
) -> Option<Paint> {
    let tile = tiles.get(name).copied()?;
    let own = matrix.and_then(|m| paint::affine(&m)).unwrap_or(Affine::IDENTITY);
    let controls = if v7.contains(name) { pattern_controls(controls)? } else { Affine::IDENTITY };
    let xf = keep_read_flat(controls, keep_read_flat(own, tile_xf(space, Some(own * controls), tile)));
    Some(Paint::Pattern { pattern: names.get(Global::Pattern, name).to_string(), xf })
}

/// Take the pattern fills and strokes of the characters `runs`, placed in the document as they were
/// read, to the type's own space, where characters keep them, by `to_type` (the document → that
/// space). A pattern whose placement there isn't finite stays as it was read.
pub(super) fn place_character_patterns(runs: &mut [vectorcraft_doc::TextRun], to_type: Affine) {
    for paint in runs.iter_mut().flat_map(|r| [&mut r.style.fill, &mut r.style.stroke]) {
        if let Paint::Pattern { xf, .. } = paint {
            let placed = keep_read_flat(*xf, to_type * *xf);
            if placed.is_finite() {
                *xf = placed;
            }
        }
    }
}

/// A pattern fill's `x y scaleX scaleY angle reflect axis shear shearAxis` as one transform of the
/// pattern's space, applied before its initial matrix: the shear (by `shear` degrees along the line
/// at `shearAxis` degrees), the reflection about the line at `axis` degrees when `reflect` isn't
/// 0, the counterclockwise rotation by `angle` degrees, the scale, then the move to `x y`. `None`
/// unless there are nine finite numbers.
fn pattern_controls(n: &[f64]) -> Option<Affine> {
    let &[x, y, sx, sy, angle, reflect, axis, shear, shear_axis] = n else { return None };
    if !n.iter().all(|v| v.is_finite()) {
        return None;
    }
    let turn = |deg: f64| Affine::rotate(deg.to_radians());
    let reflection = if reflect != 0.0 { turn(axis) * Affine::scale_non_uniform(1.0, -1.0) * turn(-axis) } else { Affine::IDENTITY };
    let shearing = if shear != 0.0 {
        turn(shear_axis) * Affine::new([1.0, 0.0, shear.to_radians().tan(), 1.0, 0.0, 0.0]) * turn(-shear_axis)
    } else {
        Affine::IDENTITY
    };
    let xf = Affine::translate((x, y)) * Affine::scale_non_uniform(sx, sy) * turn(angle) * reflection * shearing;
    xf.as_coeffs().iter().all(|v| v.is_finite()).then_some(xf)
}

/// What a style's fills paint with: the file's gradients and pattern tiles with the names they get
/// in the document, the patterns defined in the version 7 form, and art space → the document.
struct StylePaints<'a> {
    gradients: &'a HashMap<String, Gradient>,
    patterns: &'a HashMap<String, Rect>,
    names: &'a ShownNames,
    v7_patterns: &'a HashSet<String>,
    /// The brushes the file defines, which a brushed stroke names.
    brushes: &'a [super::super::brush::BrushDraft],
    /// Which of [`Self::brushes`] are kept as brushes ([`super::super::brush::kept`]).
    kept: &'a [bool],
    /// Which of them an object has opened with ([`Self::take_brushes`]).
    taken: &'a [std::cell::Cell<bool>],
    /// The brushes' art, by section name ([`Reader::brush_art`]).
    sections: &'a HashMap<String, Node>,
    /// What is worked out about [`Self::sections`] ([`super::super::brush::note_art`]).
    art: &'a HashMap<String, super::super::brush::BrushArt>,
    /// The heads of the arrowhead symbols strokes name ([`Reader::arrowheads`]).
    arrowheads: &'a HashMap<String, Option<Arc<CustomArrowhead>>>,
    /// The objects read from `%_` lines, which a drawn look doesn't draw; none for a look that is on
    /// such lines itself.
    copies: Option<&'a HashSet<NodeId>>,
    space: Affine,
    /// How far the object is turned ([`Reader::turned`]), which places a freeform gradient.
    turn: f64,
    /// Is the object type with a painted frame ([`Reader::painted_frames`])?
    framed: bool,
}

/// The brush of `drafts` that the Brushes panel keeps under `name`. `kept`: which of them are kept.
fn kept_brush<'a>(drafts: &'a [super::super::brush::BrushDraft], kept: &[bool], name: &str) -> Option<&'a super::super::brush::BrushDraft> {
    drafts.iter().zip(kept).find(|(d, kept)| **kept && d.name == name).map(|(d, _)| d)
}

impl StylePaints<'_> {
    /// The brush the Brushes panel keeps under `name`.
    fn brush(&self, name: &str) -> Option<&super::super::brush::BrushDraft> {
        kept_brush(self.brushes, self.kept, name)
    }

    /// Is `n`, an object of a drawn look, a copy on `%_` lines, or a compound path of such copies only?
    fn copied(&self, n: &Node) -> bool {
        let copy = |id: NodeId| self.copies.is_some_and(|copies| copies.contains(&id));
        copy(n.id) || matches!(&n.kind, NodeKind::Compound { children, .. } if children.iter().all(|c| copy(c.id)))
    }

    /// Does drawn look `look` draw `n`, an object in it (as [`draws_as_shown`] has them, a hidden look
    /// with every object in it shown)?
    fn drawn_in(&self, look: &Node, n: &Node) -> bool {
        !self.copied(n) && (n.visible || !look.visible)
    }

    /// Note that an object opens with style `st`, on the brush its stroke has ([`Self::taken`]) and on
    /// the art of an Art brush ([`super::super::brush::BrushArt::take`]).
    fn take_brushes(&self, st: Option<&crate::import::ai::style::ArtStyle>) {
        use crate::import::ai::brush::DraftKind;
        for item in st.into_iter().flat_map(|st| &st.items) {
            let crate::import::ai::style::StyleItem::Stroke { brush: Some((name, _)), .. } = item else { continue };
            let mut brushes = self.brushes.iter().zip(self.kept).zip(self.taken);
            let Some(((draft, _), taken)) = brushes.find(|((d, kept), _)| **kept && d.name == *name) else { continue };
            taken.set(true);
            if let DraftKind::Art { art, .. } = &draft.kind
                && let Some(art) = self.art.get(art)
            {
                art.take();
            }
        }
    }
}

/// Does `look` have the colors the path `object` is painted with in style `st`, where an Art brush in
/// Tints and Shades is among its strokes (without one, yes)? The look must have every color such a
/// brush gives its art, unless the path has no length and the brush draws nothing, and no solid
/// color that none of the style's fills and strokes paints: each as it displays (within 1/50 per
/// channel) and linked to the same swatch or none. It has a gradient or a pattern only where the
/// style does, and draws nothing but paths, compound paths and groups in their own fills and strokes:
/// the colors of an image, type or a brush's art aren't compared, nor what a clipping group leaves of
/// its members. What the look doesn't draw is left out: hidden
/// members (unless the look is hidden itself), hidden fills and strokes, members, fills and strokes
/// with an opacity of 0, guides, what a point's fills and strokes don't draw
/// ([`super::super::brush::shown_paints`]) and the copies on `%_` lines, `copies`. No, once the import
/// has spent `left` ([`super::super::brush::MAX_LOOK_COMPARISONS`]). [`styled`] takes a style with such a stroke only
/// where it is the style's one stroke, so the colors are those of one brush and a fill. With a
/// visible effect, the color check ignores images, which may show shadows or blurs. If the look
/// draws an image and has no vector paints, the caller checks the colors along with the rest of
/// the look in its pixel comparison ([`drawn_with_brushes`], [`look_alike`]). A clipping group
/// qualifies as an image only when it draws images without vector paint.
fn shaded_as_look(
    object: &Node,
    look: &Node,
    st: &crate::import::ai::style::ArtStyle,
    paints: &StylePaints,
    copies: Option<&HashSet<NodeId>>,
    left: &mut usize,
) -> bool {
    use crate::import::ai::brush::{PathBrush, drawn_paints, draws_brushed, paint_work, paints_alone, shades, shown_paints, spend, walk_painted};
    use crate::import::ai::style::StyleItem;
    use std::ops::ControlFlow;
    use vectorcraft_brush::points_alone;
    fn solid(p: &Paint) -> Option<([f32; 3], Option<&str>)> {
        match p {
            Paint::Solid { color, swatch, .. } => Some((color.to_rgb(), swatch.as_deref())),
            _ => None,
        }
    }
    let shaded = |i: &StyleItem| matches!(i, StyleItem::Stroke { brush: Some((_, PathBrush::Art(s))), .. } if shades(s));
    if !st.items.iter().any(shaded) {
        return true;
    }
    if *left == 0 {
        return false;
    }
    // Each color to look for, and whether the look must have it.
    let mut painted = vec![];
    for item in &st.items {
        let (mut own, shown) = match item {
            StyleItem::Stroke { paint, brush: Some((name, PathBrush::Art(s))), .. } if !paint.is_none() => {
                let own = paints.brush(name).and_then(|d| drawn_paints(d, s, paint, paints.sections, paints.art, left));
                let Some(own) = own else { return false };
                (own.paints, own.shown)
            }
            StyleItem::Fill(paint) | StyleItem::Stroke { paint, .. } => (vec![paint.clone()], 1),
            StyleItem::Gradient { .. } | StyleItem::Freeform(_) | StyleItem::Pattern { .. } => (vec![], 0),
        };
        // Everything in a hidden look is hidden, so the brush's own hidden art isn't told apart there.
        if look.visible {
            own.truncate(shown);
        }
        let own = own.iter().enumerate().filter_map(|(i, p)| Some((i, solid(p)?)));
        painted.extend(own.map(|(i, (rgb, swatch))| ((rgb, swatch.map(str::to_owned)), i < shown && shaded(item))));
    }
    let has_length = object.geometric_bounds().is_some_and(|b| b.width().max(b.height()) > 1e-9);
    let swatched = st.items.iter().any(|i| matches!(i, StyleItem::Gradient { .. } | StyleItem::Freeform(_) | StyleItem::Pattern { .. }));
    let mut found = vec![false; painted.len()];
    // Does the look draw an image, or a fill or stroke?
    let (mut imaged, mut vectors) = (false, false);
    let affected = st.effects.iter().any(|e| e.visible);
    let undrawn =
        |n: &Node| (look.visible && !n.visible) || (n.opacity <= 0.0 && n.id != look.id) || n.is_guide() || copies.is_some_and(|c| c.contains(&n.id));
    let known = walk_painted(look, &mut |n| {
        if !spend(left, 1) {
            return ControlFlow::Break(());
        }
        if undrawn(n) {
            return ControlFlow::Continue(false);
        }
        match n.kind {
            NodeKind::Group { clip: true, .. } if !affected || clipped_images(n, &undrawn, left, 0) != Some(true) => {
                return ControlFlow::Break(());
            }
            NodeKind::Group { clip: true, .. } | NodeKind::Image(_) if affected => {
                imaged = true;
                return ControlFlow::Continue(false);
            }
            _ => {}
        }
        // What else draws, including a brush's art, has colors that nothing here compares.
        if !paints_alone(n) || draws_brushed(n) || slot_of(n.name.as_deref()).is_some() {
            return ControlFlow::Break(());
        }
        // What a point's stroke may draw is none of the brush's art, which is filled.
        let point = points_alone(n);
        for p in shown_paints(n, point) {
            vectors = true;
            let Some((rgb, swatch)) = solid(p) else {
                if swatched {
                    continue;
                }
                return ControlFlow::Break(());
            };
            if !spend(left, painted.len().saturating_mul(paint_work(p))) {
                return ControlFlow::Break(());
            }
            let mut any = false;
            for (((want, linked), _), found) in painted.iter().zip(&mut found) {
                if rgb.iter().zip(want).all(|(a, b)| (a - b).abs() <= 0.02) && swatch == linked.as_deref() {
                    (*found, any) = (*found || !point, true);
                }
            }
            if !any {
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(true)
    });
    let mut colors = painted.iter().zip(found);
    known.is_continue() && ((imaged && !vectors) || colors.all(|((_, required), found)| found || !(*required && has_length)))
}

/// Whether `n` draws an image. Returns `None` for vector paint, unknown artwork or a limit.
/// The caller checks and charges `n`. Each child costs one unit before `undrawn` filters it out.
fn clipped_images(n: &Node, undrawn: &impl Fn(&Node) -> bool, left: &mut usize, depth: usize) -> Option<bool> {
    use crate::import::ai::brush::{shown_paints, spend};
    if depth > MAX_DEPTH || slot_of(n.name.as_deref()).is_some() || shown_paints(n, vectorcraft_brush::points_alone(n)).next().is_some() {
        return None;
    }
    let children = match &n.kind {
        NodeKind::Image(_) => return Some(true),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => return Some(false),
        NodeKind::Group { children, .. } => children,
        _ => return None,
    };
    let mut imaged = false;
    for child in children {
        if !spend(left, 1) {
            return None;
        }
        if !undrawn(child) {
            imaged |= clipped_images(child, undrawn, left, depth + 1)?;
        }
    }
    Some(imaged)
}

/// A placed file's `` ` `` operands → its matrix, its box and its path: an array of six numbers, four
/// numbers, three more or none, and a string. `None` for any other shape or a number that isn't
/// finite.
fn tick(vals: &[V]) -> Option<(Affine, Rect, String)> {
    let [V::Arr(m), rest @ .., V::Str(path)] = vals else { return None };
    let m = <[f64; 6]>::try_from(m.iter().map(V::num).collect::<Option<Vec<f64>>>()?).ok()?;
    let nums: Vec<f64> = rest.iter().map(V::num).collect::<Option<_>>()?;
    let [x0, y0, x1, y1] = match nums.as_slice() {
        [x0, y0, x1, y1] | [x0, y0, x1, y1, _, _, _] => [*x0, *y0, *x1, *y1],
        _ => return None,
    };
    m.iter().chain(&nums).all(|v| v.is_finite()).then(|| (Affine::new(m), Rect::new(x0, y0, x1, y1), obj::text(path)))
}

/// The paint of `item`, a fill or stroke of `n`, with a gradient that is fitted to `n` at the place that the fit gives it.
/// An object without bounds places none.
fn paint_in_place<'n>(n: &Node, item: &'n AppearanceItem) -> Cow<'n, Paint> {
    use vectorcraft_color::gradient::GradientKind;
    let paint = item.paint();
    let Paint::Gradient(fitted) = paint else { return Cow::Borrowed(paint) };
    if fitted.geom.is_some() || !matches!(fitted.gradient.kind, GradientKind::Linear | GradientKind::Radial) {
        return Cow::Borrowed(paint);
    }
    let Some(bounds) = n.geometric_bounds() else { return Cow::Borrowed(paint) };
    let mut placed = fitted.clone();
    placed.pin(match item {
        AppearanceItem::Fill(_) => bounds,
        AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
    });
    Cow::Owned(Paint::Gradient(placed))
}

/// The gradients and patterns `look` paints with, placed as it draws them ([`paint_in_place`]), by their swatch's name
/// (the first of each; a pattern's name after `PATTERN_KEY`). With `fill_patterns`, a pattern only
/// where the look fills with it: a style's pattern is a fill, so a path's stack takes it from the
/// look's fills alone (type keeps taking it from either). Gradients along or across a stroke have
/// no placement on the page. `moved` gets each gradient and pattern that
/// the look also places elsewhere than its first placement, as the topmost of them has it. A compound
/// path draws with its own paint, so the paints its members were read with are left out, as are the
/// objects that aren't `drawn` and the fills and strokes that aren't `painted`.
fn placed_paints(
    look: &Node,
    out: &mut HashMap<String, Paint>,
    moved: &mut HashMap<String, Paint>,
    fill_patterns: bool,
    drawn: &dyn Fn(&Node) -> bool,
    painted: &dyn Fn(&AppearanceItem) -> bool,
    depth: usize,
) {
    if depth > MAX_DEPTH || !drawn(look) {
        return;
    }
    for item in look.appearance.items.iter().filter(|i| painted(i)) {
        let key = match item.paint() {
            Paint::Gradient(_) if matches!(item, AppearanceItem::Stroke(s) if s.gradient_mode != StrokeGradientMode::Within) => None,
            Paint::Gradient(g) => g.swatch.clone(),
            Paint::Pattern { pattern, .. } if item.is_fill() || !fill_patterns => Some(format!("{PATTERN_KEY}{pattern}")),
            _ => None,
        };
        if let Some(key) = key {
            let paint = paint_in_place(look, item);
            match out.get(&key) {
                Some(first) => {
                    let same = match (first, &*paint) {
                        // A file may define a name again: with other stops it is another gradient.
                        (Paint::Gradient(a), Paint::Gradient(b)) => same_place(a, b) && a.gradient == b.gradient,
                        (first, paint) => first == paint,
                    };
                    if !same || moved.contains_key(&key) {
                        moved.insert(key, paint.into_owned());
                    }
                }
                None => {
                    out.insert(key, paint.into_owned());
                }
            }
        }
    }
    if matches!(look.kind, NodeKind::Compound { .. }) {
        return;
    }
    for c in look.children().into_iter().flatten() {
        placed_paints(c, out, moved, fill_patterns, drawn, painted, depth + 1);
    }
}

/// Is fill or stroke `item` shown, with an opacity above 0?
pub(super) fn item_shows(item: &AppearanceItem) -> bool {
    item.visible() && item.opacity() > 0.0
}

/// Do placed gradients `a` and `b` lie at the same place, within what the file's numbers round to (a
/// hundredth of a point and a ten-thousandth of the longer gradient's length)? Radial ones may give the
/// same ellipse by different points of it. Linear ones must also run the same way, to a few degrees,
/// however short they are: past its ends, a ramp paints everything on either side of it.
pub(in crate::import::ai) fn same_place(a: &vectorcraft_color::gradient::GradientPaint, b: &vectorcraft_color::gradient::GradientPaint) -> bool {
    let length = |g: &vectorcraft_color::gradient::GradientPaint| g.geom.map_or(0.0, |geom| geom.length());
    same_place_within(a, b, 1e-2 + 1e-4 * length(a).max(length(b)))
}

/// Compare against a fitted gradient before dropping an explicit placement. The tolerance covers
/// the file matrix's coordinate rounding, including large-canvas scaling, without growing with
/// the length of the gradient.
pub(super) fn same_fitted_place(a: &vectorcraft_color::gradient::GradientPaint, b: &vectorcraft_color::gradient::GradientPaint) -> bool {
    same_place_within(a, b, 1e-3)
}

fn same_place_within(a: &vectorcraft_color::gradient::GradientPaint, b: &vectorcraft_color::gradient::GradientPaint, within: f64) -> bool {
    let radial = a.gradient.kind != vectorcraft_color::gradient::GradientKind::Linear;
    let (Some(a), Some(b)) = (a.geom, b.geom) else { return a.geom.is_none() && b.geom.is_none() && a.angle == b.angle };
    let near = |p: craft_geom::Point, q: craft_geom::Point| (p - q).hypot() <= within;
    let focal = match (a.focal, b.focal) {
        (Some(p), Some(q)) => near(p, q),
        (p, q) => p.is_none() && q.is_none(),
    };
    // How far a radial gradient's ellipse reaches from its center towards `d`. Both reach as far along
    // the axes of each and halfway between them only when they are the same ellipse.
    let reach = |g: &vectorcraft_color::gradient::GradientGeom, d: Vec2| {
        let u = g.end - g.start;
        u.dot(d).hypot(g.aspect * u.cross(d))
    };
    let shape = if radial {
        [&a, &b].into_iter().all(|g| {
            let axis = (g.end - g.start).atan2();
            (0..4).map(|q| Vec2::from_angle(axis + f64::from(q) * std::f64::consts::FRAC_PI_4)).all(|d| (reach(&a, d) - reach(&b, d)).abs() <= within)
        })
    } else {
        let (u, v) = (a.end - a.start, b.end - b.start);
        near(a.end, b.end) && u.cross(v).abs() <= 0.1 * u.dot(v)
    };
    focal && near(a.start, b.start) && shape
}

/// Is `n` a path, a compound path or a group without a clip, the objects whose outline the effects
/// that move it (Transform, Twist, Free Distort, and Pucker & Bloat at another amount than 0) are
/// read on? Images, type (and a text object's slot, filled with type placed where the page has it)
/// and live objects draw more than their outline.
fn has_outline(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { clip: false, .. }) && slot_of(n.name.as_deref()).is_none()
}

/// Is `n` one of the objects whose outline an effect moves ([`has_outline`]), with no opacity mask?
pub(super) fn outlines_only(n: &Node) -> bool {
    has_outline(n) && n.extras().mask.is_none()
}

/// Does `n`, inside an object whose outline an effect moves, have an outline ([`has_outline`]), and
/// everything in it too? Deeper than [`MAX_DEPTH`] counts as no.
fn all_outlines(n: &Node, depth: usize) -> bool {
    depth <= MAX_DEPTH && has_outline(n) && n.children().into_iter().flatten().all(|c| all_outlines(c, depth + 1))
}

/// Does `paint` have a place of its own: a gradient or a pattern?
fn placed_paint(paint: &Paint) -> bool {
    matches!(paint, Paint::Gradient(_) | Paint::Pattern { .. })
}

/// Does `n`, or anything in it (to [`MAX_DEPTH`]), paint with a gradient or a pattern?
fn paints_placed(n: &Node, depth: usize) -> bool {
    depth > MAX_DEPTH
        || n.appearance.items.iter().any(|i| placed_paint(i.paint()))
        || n.children().into_iter().flatten().any(|c| paints_placed(c, depth + 1))
}

/// Does `n` itself, whatever is in it, have more for an effect around it to move than its outline:
/// an opacity mask, a gradient or pattern, or effects of its own?
fn more_than_outline(n: &Node) -> bool {
    n.extras().mask.is_some()
        || !n.appearance.effects.is_empty()
        || n.appearance.items.iter().any(|i| !i.effects().is_empty() || placed_paint(i.paint()))
}

/// Does `n`, inside an object whose outline an effect moves, move with it as its outline alone: is
/// it and everything in it [`outlines_only`] with nothing else to move ([`more_than_outline`])?
/// Deeper than [`MAX_DEPTH`] counts as no.
pub(super) fn moves_alike(n: &Node, depth: usize) -> bool {
    depth <= MAX_DEPTH && outlines_only(n) && !more_than_outline(n) && n.children().into_iter().flatten().all(|c| moves_alike(c, depth + 1))
}

/// Does an effect that moves the outline of `object` move nothing but outlines and solid colors, so
/// that what it draws needs no check against the drawn look? `gradient` says whether the object
/// itself paints with a gradient or pattern.
fn moves_plainly(object: &Node, gradient: bool) -> bool {
    !gradient && object.extras().mask.is_none() && object.children().into_iter().flatten().all(|c| moves_alike(c, 1))
}

/// Does `appearance`, on `object`, have an effect that moves the outline and more to move than
/// outlines and solid colors ([`moves_plainly`]), so that it is read only where it draws as the
/// object's drawn look ([`moved_alike`])? So is a path or compound path with a stroke under a Twist,
/// which the file measures with the stroke ([`measure_with_strokes`]). Type keeps such an effect
/// without a check.
fn moves_more(object: &Node, appearance: &Appearance) -> bool {
    let twisted_stroke = || {
        matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && paints_stroke(appearance)
            && appearance.effects.iter().any(|e| e.visible && e.id == "distort.twist")
    };
    slot_of(object.name.as_deref()).is_none()
        && appearance.effects.iter().any(crate::import::ai::style::moves_outline)
        && (twisted_stroke() || !moves_plainly(object, appearance.items.iter().any(|i| placed_paint(i.paint()))))
}

/// Does group `object` hold some of the `looks` retained for its members under a Transform that scales
/// strokes apart from their outlines ([`scales_strokes_apart`])? A retained member can be such an outline.
fn scales_retained_members(object: &Node, appearance: &Appearance, looks: &HashSet<NodeId>) -> bool {
    !looks.is_empty() && matches!(object.kind, NodeKind::Group { .. }) && scales_strokes_apart(appearance) && looks_inside(object, looks) > 0
}

/// Has `appearance` a Transform that may move a stroke's filled outline differently from the stroke the
/// file draws: an uneven scale, or one with Scale Strokes off?
fn scales_strokes_apart(appearance: &Appearance) -> bool {
    appearance.effects.iter().any(|effect| {
        if !effect.visible || effect.id != "distort.transform" || !random_transform::flag(&effect.params, "objects", true) {
            return false;
        }
        let scale = |axis| random_transform::num(&effect.params, axis, 100.0).abs();
        let (h, v) = (scale("scaleH"), scale("scaleV"));
        h != v || (h != 100.0 && !random_transform::flag(&effect.params, "strokes", false))
    })
}

/// Does `appearance` have a stroke that shows?
fn paints_stroke(appearance: &Appearance) -> bool {
    appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.opacity > 0.0 && s.width > 0.0 && !s.paint.is_none()))
}

/// The most points of a drawn look that [`measure_with_strokes`] measures from.
const MAX_LOOK_POINTS: usize = 512;

/// The most point-to-segment distances that [`measure_with_strokes`] works out for one outline.
const MAX_LOOK_PAIRS: usize = 4_000_000;

/// The most of them for all the objects of one import, definitions included: 16 outlines' worth.
pub const MAX_FILE_LOOK_PAIRS: usize = 16 * MAX_LOOK_PAIRS;

/// Measure the shown Warps and Twists on path or compound path `object`, whose `appearance` paints a
/// stroke, from the bounds with the strokes where that puts its outline and the edges of its strokes
/// closer to the points of its drawn look `look` ([`vectorcraft_effects::STROKE_BOUNDS`]). The points of the look's `copies`, on
/// `%_` lines, are left out. The effects stay as they are where the look has no points, where a fill or
/// stroke has an effect of its own that gives it another outline, and where either outline is too
/// detailed ([`MAX_LOOK_PAIRS`]) or needs more distances than are `left`, which they are taken from.
pub fn measure_with_strokes(object: &Node, appearance: &mut Appearance, look: &Node, copies: &HashSet<NodeId>, left: &mut usize) {
    /// Add the anchors of the paths in `n`, but for those in `copies`, to `out`.
    fn anchors(n: &Node, copies: &HashSet<NodeId>, depth: usize, out: &mut Vec<kurbo::Point>) {
        if depth > MAX_DEPTH || copies.contains(&n.id) {
            return;
        }
        if let Some(path) = n.path_data() {
            out.extend(path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p)));
        }
        n.children().into_iter().flatten().for_each(|c| anchors(c, copies, depth + 1, out));
    }
    let measured = |e: &Effect| e.visible && vectorcraft_effects::takes_stroke_bounds(&e.id);
    let reshaped = appearance.items.iter().any(|i| i.visible() && vectorcraft_effects::has_geometry(i.effects()));
    if *left == 0 || reshaped || !paints_stroke(appearance) || !appearance.effects.iter().any(measured) {
        return;
    }
    let Some((path, _)) = whole_path(object) else { return };
    let Some(bounds) = path.bounds() else { return };
    let mut points = vec![];
    anchors(look, copies, 0, &mut points);
    let points: Vec<kurbo::Point> = points.iter().copied().step_by(points.len().div_ceil(MAX_LOOK_POINTS).max(1)).collect();
    if points.is_empty() {
        return;
    }
    // How far the edges of the strokes are from the outline: a look can hold a stroke as its filled outline.
    let edges: Vec<f64> = appearance
        .items
        .iter()
        .filter_map(|i| match i {
            AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => {
                Some(if s.align == vectorcraft_doc::StrokeAlign::Center { s.width / 2.0 } else { s.width })
            }
            _ => None,
        })
        .collect();
    // The sum of the distances from the look's points to the outline that `appearance` draws, or to the
    // edges of its strokes.
    let mut away = |appearance: &Appearance| {
        use kurbo::{ParamCurve, ParamCurveNearest};
        let mut n = object.clone();
        n.appearance = appearance.clone().into();
        let drawn = vectorcraft_effects::apply_geometry_with(&appearance.effects, &path, bounds, &vectorcraft_effects::GeomContext::of(&n));
        let most = MAX_LOOK_PAIRS.min(*left) / points.len();
        let mut lines: Vec<kurbo::Line> = vec![];
        for segment in drawn.to_bezpath().segments() {
            let mut from = segment.start();
            craft_geom::flatten([kurbo::PathEl::MoveTo(from), segment.as_path_el()], OUTLINE_FLATNESS, |el| {
                if let kurbo::PathEl::LineTo(to) = el {
                    lines.push(kurbo::Line::new(from, to));
                    from = to;
                }
            });
            if lines.len() > most {
                *left = left.saturating_sub(lines.len().saturating_mul(points.len()));
                return None;
            }
        }
        *left = left.saturating_sub(lines.len().saturating_mul(points.len()));
        let nearest = |p: &kurbo::Point| {
            let from = lines.iter().map(|l| l.nearest(*p, 1e-6).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
            edges.iter().map(|edge| (from - edge).abs()).fold(from, f64::min)
        };
        Some(points.iter().map(nearest).sum::<f64>()).filter(|sum| sum.is_finite())
    };
    let mut stroked = appearance.clone();
    for e in stroked.effects.iter_mut().filter(|e| measured(e)) {
        e.params[vectorcraft_effects::STROKE_BOUNDS] = true.into();
    }
    if let (Some(plain), Some(with)) = (away(appearance), away(&stroked))
        && with < plain
    {
        *appearance = stroked;
    }
}

/// Add to `out` the shown objects in `n` (to [`MAX_DEPTH`]) that have more to move than their
/// outline ([`more_than_outline`]), and those that paint in an object with an opacity mask or, with
/// `within`, in one with effects, which can leave out one of them alone. Each comes after the
/// containers it is in, `around` (those around `n`) and `n` first ([`Members::alone`]). Stops once
/// `out` has more than `most`.
fn moved_members<'a>(n: &'a Node, within: bool, most: usize, around: &mut Vec<&'a Node>, out: &mut Vec<Vec<&'a Node>>) {
    let within = within || n.extras().mask.is_some();
    // A compound path paints as one.
    if around.len() > MAX_DEPTH || matches!(n.kind, NodeKind::Compound { .. }) {
        return;
    }
    let Some(children) = n.children() else { return };
    around.push(n);
    for c in children.iter().filter(|c| c.visible) {
        if out.len() > most {
            break;
        }
        if more_than_outline(c) || (within && c.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none())) {
            out.push(around.iter().copied().chain([&**c]).collect());
        }
        moved_members(c, within || !c.appearance.effects.is_empty(), most, around, out);
    }
    around.pop();
}

/// The [`moved_members`] of an object, each made alone only when it is drawn: with an effect around
/// it, it is a copy of all the art in it.
struct Members<'a> {
    /// Each member after the containers it is in, the outermost first.
    members: Vec<Vec<&'a Node>>,
    /// The containers met so far, by address: each without its members, and their [`members_box`].
    containers: HashMap<*const Node, (Node, Option<Node>)>,
}

impl<'a> Members<'a> {
    /// Those in `n`, or the first `most` and one more when it has more than that.
    fn of(n: &'a Node, most: usize) -> Self {
        let mut members = vec![];
        moved_members(n, false, most, &mut vec![], &mut members);
        Self { members, containers: HashMap::new() }
    }

    fn len(&self) -> usize {
        self.members.len()
    }

    /// Member `i` alone in copies of the containers around it, so that their opacity masks hide of
    /// it what they do among the others, and their effects move it as they do there
    /// ([`members_box`]).
    fn alone(&mut self, i: usize) -> Option<Node> {
        let (&member, containers) = self.members.get(i)?.split_last()?;
        let mut alone = member.clone();
        for &n in containers.iter().rev() {
            let (around, bounds) = self.containers.entry(std::ptr::from_ref(n)).or_insert_with(|| {
                let mut around = n.clone();
                around.appearance.items.clear();
                if let Some(members) = around.children_mut() {
                    members.clear();
                }
                (around, members_box(n))
            });
            alone = alone_in(around, bounds.as_ref(), alone);
        }
        Some(alone)
    }
}

/// `member` alone in container `around`. With `bounds`, the box of all the members `around` stands
/// for ([`members_box`]), the effects of `around` that reshape it are applied to the member as they
/// are among the others, and the box is left out again, so that the effects of a container around it
/// aren't measured from it.
fn alone_in(around: &Node, bounds: Option<&Node>, member: Node) -> Node {
    let holding = |children: Vec<Node>| {
        let mut n = around.clone();
        if let Some(members) = n.children_mut() {
            members.extend(children.into_iter().map(Arc::new));
        }
        n
    };
    let Some(bounds) = bounds else { return holding(vec![member]) };
    let boxed = holding(vec![bounds.clone(), member]);
    let Some(mut drawn) = vectorcraft_effects::evaluate_container(None, &boxed) else { return boxed };
    match drawn.children_mut() {
        Some(members) if members.len() == 2 => {
            members.remove(0);
            drawn
        }
        _ => boxed,
    }
}

/// An unpainted rectangle as large as all the members of container `n` with their own effects drawn,
/// which are what the effects of `n` are measured from: with it, they move one member alone as they
/// do among the others. `None` when `n` has no effect that reshapes it, and when it has one that
/// makes copies or a Pathfinder effect, which would take the rectangle as a member.
fn members_box(n: &Node) -> Option<Node> {
    let effects = &n.appearance.effects;
    if !vectorcraft_effects::has_geometry(effects) || vectorcraft_effects::geometry_makes_copies(effects) || vectorcraft_effects::has_pathfinder(n) {
        return None;
    }
    // A Transform that moves nothing: the members are drawn for it, and stay where they are.
    let still = vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({}))?;
    let mut members = n.clone();
    members.appearance = Appearance { effects: vec![still], ..Appearance::default() }.into();
    members.extras_mut().mask = None;
    let drawn = vectorcraft_effects::evaluate_container(None, &members)?;
    Some(Node::path(n.id, craft_geom::shapes::rectangle(drawn.geometric_bounds()?), Appearance::default()))
}

/// Does the comparison with a drawn look draw all of `n` that shows, the art of its opacity masks
/// and of the patterns it paints with included? It has only the patterns and images of `shared`: a
/// pattern a symbol's definition paints with, a brush, a symbol instance and type not laid out yet
/// draw alike whatever they are. `seen` holds the names of the patterns looked at.
fn drawn_whole(n: &Node, shared: &crate::import::ai::envelope::Shared<'_>, depth: usize, seen: &mut HashSet<String>) -> bool {
    if !n.visible {
        return true;
    }
    let whole = match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } => slot_of(n.name.as_deref()).is_none(),
        NodeKind::Image(image) => shared.images.contains_key(&image.key),
        _ => false,
    };
    depth <= MAX_DEPTH
        && whole
        && n.extras().mask.as_deref().is_none_or(|m| m.disabled || drawn_whole(&m.art, shared, depth + 1, seen))
        && n.appearance.items.iter().all(|i| {
            if matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_some()) {
                return false;
            }
            let Paint::Pattern { pattern, .. } = i.paint() else { return true };
            !seen.insert(pattern.to_string())
                || shared.patterns.iter().find(|p| p.name == *pattern).is_some_and(|p| p.art.iter().all(|a| drawn_whole(a, shared, depth + 1, seen)))
        })
        && n.children().into_iter().flatten().all(|c| drawn_whole(c, shared, depth + 1, seen))
}

/// Does `n` or anything in it (to [`MAX_DEPTH`]) have a stroke that paints?
pub(super) fn strokes(n: &Node, depth: usize) -> bool {
    depth > MAX_DEPTH
        || n.appearance.items.iter().any(|i| !i.is_fill() && !i.paint().is_none())
        || n.children().into_iter().flatten().any(|c| strokes(c, depth + 1))
}

/// Are all of path or compound path `n`'s segments straight, each anchor's handles on it? Any other
/// object, a group included, counts as no.
fn straight(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().flat_map(|s| &s.anchors).all(|a| a.h_in == a.p && a.h_out == a.p),
        NodeKind::Compound { children, .. } => children.iter().all(|c| matches!(c.kind, NodeKind::Path { .. }) && straight(c)),
        _ => false,
    }
}

/// Is neither `n` nor anything in it a guide? Deeper than [`MAX_DEPTH`] counts as no.
fn no_guides(n: &Node, depth: usize) -> bool {
    depth <= MAX_DEPTH && !n.is_guide() && n.children().into_iter().flatten().all(|c| no_guides(c, depth + 1))
}

/// Is `n` a compound path or group with a guide in it whose bounds reach past the bounds of the rest
/// of its art, or with guides only? Members are looked into to [`MAX_DEPTH`]; deeper counts as yes.
/// Any other object counts as no.
fn guides_reach_past(n: &Node) -> bool {
    /// Adds the bounds of the guides in `n`'s members to `guides` and of the rest to `art`; false when
    /// it is deeper than [`MAX_DEPTH`].
    fn split(n: &Node, depth: usize, guides: &mut Option<Rect>, art: &mut Option<Rect>) -> bool {
        depth <= MAX_DEPTH
            && n.children().into_iter().flatten().all(|c| match c.children() {
                _ if c.is_guide() => {
                    *guides = craft_geom::union_opt(*guides, c.geometric_bounds());
                    true
                }
                Some(_) => split(c, depth + 1, guides, art),
                None => {
                    *art = craft_geom::union_opt(*art, c.geometric_bounds());
                    true
                }
            })
    }
    if !matches!(n.kind, NodeKind::Compound { .. } | NodeKind::Group { .. }) {
        return false;
    }
    let (mut guides, mut art) = (None, None);
    !split(n, 0, &mut guides, &mut art) || guides.is_some_and(|g| art.is_none_or(|o| o.union(g) != o))
}

/// Do Transform params `p` scale, turn or reflect, so that where the object's bounds lie changes
/// what they draw? Moving alone doesn't. A value that is missing or can't be read counts as one that does.
fn transform_measures(p: &serde_json::Value) -> bool {
    let turned_on = |key: &str| p.get(key).and_then(random_transform::read_switch) != Some(false);
    random_transform::number(p, "scaleH") != Some(100.0)
        || random_transform::number(p, "scaleV") != Some(100.0)
        || random_transform::number(p, "rotate") != Some(0.0)
        || turned_on("reflectX")
        || turned_on("reflectY")
}

/// Do Free Distort params `p` move a corner of the box, so that where the object's bounds lie
/// changes what they draw?
fn free_distort_measures(p: &serde_json::Value) -> bool {
    p["corners"] != serde_json::json!([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]])
}

/// Do Free Distort params `p` move every corner of the box by as much, or none, so that the box
/// keeps its size and shape? The corners are divided out of the file's rounded decimals.
fn shifts_box(p: &serde_json::Value) -> bool {
    let at = |corner: usize, axis: usize| p["corners"][corner][axis].as_f64();
    [(0, 0.0, 0.0), (1, 1.0, 0.0), (2, 1.0, 1.0), (3, 0.0, 1.0)].into_iter().all(|(corner, x, y)| {
        [(0, x), (1, y)].into_iter().all(|(axis, unit)| match (at(0, axis), at(corner, axis)) {
            (Some(first), Some(v)) => (v - unit - first).abs() <= 1e-5,
            _ => false,
        })
    })
}

/// The largest Twist angle, in degrees either way, read as a live effect on an object that isn't a
/// path or compound path with straight segments: VectorCraft's own limit. An object with a larger
/// Twist keeps the file's drawn look.
const MAX_TWIST: f64 = 90.0;

/// The largest Twist angle, in degrees either way, read as a live effect on a path or compound path
/// with straight segments: VectorCraft's own limit. One with a larger Twist keeps the file's drawn
/// look.
const MAX_STRAIGHT_TWIST: f64 = 180.0;

/// Is `object` one that style `st`, whose effect moves the outline, may be read on? It and
/// everything in it is an outline ([`all_outlines`]). Where there is more to move than outlines and
/// solid colors, the caller also checks that the live effect draws as the drawn look
/// ([`moves_more`]). Twist is read only when nothing is painted with a gradient or pattern, which
/// it leaves where they are placed, nothing is stroked and its angle is a number: up to
/// [`MAX_STRAIGHT_TWIST`] degrees either way on a path or compound path with straight segments (only
/// at 0° when its guide members reach past its other members, see [`guides_reach_past`]), or up to
/// [`MAX_TWIST`] degrees either way on another object with no guide in it. Transform that scales,
/// turns or reflects is read only when nothing is stroked (its reference point lies on the bounds
/// without strokes) and, unless Transform Objects is off, no guide reaches past the rest of the
/// object's art ([`guides_reach_past`]). Free Distort that moves a corner of a group is read only
/// when no guide in the group reaches past the rest of its art. The live effect is measured from
/// bounds that take in the guides, so such an object keeps its drawn look. A group with members read
/// live that keep it from this, or that draws unlike its drawn look with them, is asked about again
/// with their drawn looks in their places ([`super::member_looks`]).
fn moves_with(object: &Node, st: &crate::import::ai::style::ArtStyle) -> bool {
    moves_as_style(object, st, false)
}

/// [`moves_with`], and with `compared`, for a caller that compares the object with its drawn look, also
/// on a path or compound path that `st` strokes under a Twist ([`moves_more`]) or a shown Transform that
/// makes copies ([`makes_copies`]).
fn moves_as_style(object: &Node, st: &crate::import::ai::style::ArtStyle, compared: bool) -> bool {
    use crate::import::ai::style::StyleItem;
    let compared = compared && matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let stroked = st.items.iter().any(|i| matches!(i, StyleItem::Stroke { paint, .. } if !paint.is_none()))
        || object.children().into_iter().flatten().any(|c| strokes(c, 1));
    let placed_paints = || paints_gradient(st) || object.children().into_iter().flatten().any(|c| paints_placed(c, 1));
    // A freeform gradient is placed by the object's own outline.
    !st.items.iter().any(|i| matches!(i, StyleItem::Freeform(_)))
        && all_outlines(object, 0)
        && st.effects.iter().all(|e| match e.id.as_str() {
            "distort.twist" => {
                let angle = random_transform::number(&e.params, "angle");
                let within = |limit: f64| angle.is_some_and(|a| a.abs() <= limit);
                (!stroked || (compared && e.visible))
                    && !placed_paints()
                    && if straight(object) {
                        within(MAX_STRAIGHT_TWIST) && (angle == Some(0.0) || !guides_reach_past(object))
                    } else {
                        no_guides(object, 0) && within(MAX_TWIST)
                    }
            }
            "distort.transform" => {
                let p = &e.params;
                // With Transform Objects off, no outline is placed from the bounds. A style read here
                // paints with no pattern (`simple`), and what Transform Patterns does to a member's is
                // checked against the drawn look (`moves_more`).
                let placed = random_transform::flag(p, "objects", true);
                let copied = compared && e.visible && random_transform::copies(p) > 0;
                !transform_measures(p) || ((!stroked || copied) && (!placed || !guides_reach_past(object)))
            }
            "distort.freeDistort" => {
                !matches!(object.kind, NodeKind::Group { .. }) || !free_distort_measures(&e.params) || !guides_reach_past(object)
            }
            _ => true,
        })
}

/// Is `object` an image to which `appearance` gives another shape or place, with a Warp or a Transform?
fn is_reshaped_image(object: &Node, appearance: &Appearance) -> bool {
    matches!(object.kind, NodeKind::Image(_)) && appearance.effects.iter().any(|e| e.id.starts_with("warp.") || e.id == "distort.transform")
}

/// Does style `st` fill with a gradient?
fn paints_gradient(st: &crate::import::ai::style::ArtStyle) -> bool {
    st.items.iter().any(|i| matches!(i, crate::import::ai::style::StyleItem::Gradient { .. }))
}

/// Does `live`, whose effect moves more than its outline ([`moves_more`]), draw as its drawn look
/// `plain` (both from [`to_compare`])? Checking it spends one of `checks` for the object and one for
/// each of its [`moved_members`]. With too few left, or with art the comparison can't draw
/// ([`drawn_whole`]), it doesn't. The differences of an object with a centered width array are weighed
/// against its stroke `varied`. What geometry effects make is taken from what `spent` has left.
fn moved_alike(
    live: &Node,
    plain: &Node,
    varied: Option<&WeighedStroke>,
    layer: NodeId,
    shared: &crate::import::ai::envelope::Shared<'_>,
    checks: &mut usize,
    spent: &mut Spent,
) -> bool {
    // Spent first: looking through the art a comparison can't draw takes time too.
    let Some(left) = checks.checked_sub(1) else { return false };
    *checks = left;
    let mut seen = HashSet::new();
    if !drawn_whole(live, shared, 0, &mut seen) || !drawn_whole(plain, shared, 0, &mut seen) {
        return false;
    }
    let mut members = Members::of(live, left);
    let Some(left) = checks.checked_sub(members.len()) else { return false };
    *checks = left;
    crate::import::ai::envelope::moved_alike(live, plain, (members.len(), &mut |i| members.alone(i)), varied, layer, shared, spent)
}

/// The objects read from `%_` lines, and the type among them that is kept.
type LookIds<'a> = (&'a HashSet<NodeId>, &'a HashSet<NodeId>);

/// Whether each object shows by its own state, and the hidden objects joined with others.
type LookStates<'a> = (&'a HashMap<NodeId, bool>, &'a HashSet<NodeId>);

/// Does `object` with `appearance`, whose effect moves more than its outline ([`moves_more`]), draw as
/// `look`, its drawn look, as [`look_alike`] takes both (the look `hidden` when it is on `%_` lines
/// itself, `ids` and `states` as there), on a layer id no other node has? It takes `moves`
/// ([`moved_alike`]), and with a Transform that makes copies, which also have to be seen in the look,
/// one of `copies`. What geometry effects make for it is taken from `work`. `centered`: does it have a
/// stroke with one centered width array, which the differences are weighed against?
fn moved_as_look(
    object: &Node,
    appearance: &Appearance,
    (look, hidden): (&Node, bool),
    centered: bool,
    (ids, states): (LookIds<'_>, LookStates<'_>),
    (layer, shared): (NodeId, &crate::import::ai::envelope::Shared<'_>),
    (moves, copies, work): (&mut usize, &mut crate::import::ai::CopyChecks, &mut EffectWork),
) -> bool {
    let varied = centered.then(|| varied_stroke(object, appearance)).flatten();
    let copied = makes_copies(object, appearance);
    if *moves == 0 || varied.is_some() != centered || copied && !copies.take(object, appearance) {
        return false;
    }
    let (live, plain) = to_compare(object, appearance, look, ids, states, hidden);
    let mut spent = Spent::with_work(*work);
    let alike = moved_alike(&live, &plain, varied.as_ref(), layer, shared, moves, &mut spent)
        && (!copied || look_alike(object, appearance, look, varied.as_ref(), ids, states, hidden, layer, shared, &[], &mut spent));
    *work = spent.work;
    alike
}

/// Is `object` a path or compound path to which `appearance` gives a Warp that shows, or an effect that
/// shows and reshapes a fill or stroke that paints ([`crate::import::ai::envelope::bends_path`])?
fn is_reshaped_path(object: &Node, appearance: &Appearance) -> bool {
    matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && crate::import::ai::envelope::bends_path(appearance)
}

/// `object` with `appearance` and without its opacity mask, which its drawn look doesn't hold.
fn without_mask(object: &Node, appearance: &Appearance) -> Node {
    let mut n = object.clone();
    n.appearance = appearance.clone().into();
    if n.extras().mask.is_some() {
        n.extras_mut().mask = None;
    }
    n
}

/// `object`, an image to which `appearance` gives a shadow, glow, feather or blur that shows, with all its
/// effects and without its opacity mask; `None` for any other object.
fn image_with_shadows(object: &Node, appearance: &Appearance) -> Option<Node> {
    let shows = matches!(object.kind, NodeKind::Image(_)) && appearance.effects.iter().any(|e| e.visible && !vectorcraft_effects::is_geometry(&e.id));
    shows.then(|| without_mask(object, appearance))
}

/// What of `object`, a [reshaped image](is_reshaped_image) or a [reshaped path](is_reshaped_path) with
/// `appearance`, is compared with `look`, its drawn look: it without what the look doesn't hold, and how
/// many of the import's checks that takes, one for a path. `None` for an image that keeps its look, as
/// one whose own alpha channel became its opacity mask (`alpha_masked`) does, and one with a blur that
/// doesn't draw in the file's order.
fn compared_art(object: &Node, appearance: &Appearance, look: &Node, alpha_masked: bool) -> Option<(Node, usize)> {
    use crate::import::ai::image_look;
    if !matches!(object.kind, NodeKind::Image(_)) {
        return Some((without_mask(object, appearance), 1));
    }
    let whole = !alpha_masked && image_look::can_compare(appearance, look) && image_look::blurs_follow(appearance);
    whole.then(|| (image_look::without_raster_effects(object, appearance), image_look::checks_needed(appearance)))
}

/// `compare`, given the shares of the pages that `object`, compared with its drawn look, may use: what
/// `spent` leaves, and for a path or compound path its own shares too
/// ([`crate::import::ai::envelope::Spent::for_path`]).
fn within_shares(
    object: &Node,
    spent: &mut crate::import::ai::envelope::Spent,
    compare: impl FnOnce(&mut crate::import::ai::envelope::Spent) -> bool,
) -> bool {
    if matches!(object.kind, NodeKind::Image(_)) { compare(spent) } else { spent.for_path(compare) }
}

/// Can VectorCraft draw `object` with `appearance`, whatever the widths of its strokes are, a little apart
/// from its drawn look: with dashes aligned to corners, as an image with a Warp or Transforms, as a path
/// with a Warp or an effect that reshapes a fill or stroke, or with the copies of a Transform?
fn draws_apart(object: &Node, appearance: &Appearance) -> bool {
    aligns_dashes(appearance) || is_reshaped_image(object, appearance) || is_reshaped_path(object, appearance) || makes_copies(object, appearance)
}

/// Is `object`, which isn't type, compared with the pages it is on once the layers are read when a file
/// holds it with its style in the art of an opacity mask ([`super::super::WarpedType::settle_masked`]):
/// may it draw a little apart from its drawn look ([`draws_apart`]), does an effect move more than its
/// outline ([`moves_more`]), or is it a group with paint of its own, or with effects that may have it read
/// with the drawn looks of its members ([`with_member_looks`], [`scales_retained_members`])?
pub fn compared_in_mask(object: &Node) -> bool {
    let ap = &object.appearance;
    let with_looks = || {
        use crate::import::ai::style::ArtStyle;
        let st = ArtStyle { effects: ap.effects.clone(), ..ArtStyle::default() };
        scales_strokes_apart(ap) || (st.moves_outline() && !moves_with(object, &st))
    };
    draws_apart(object, ap) || moves_more(object, ap) || (matches!(object.kind, NodeKind::Group { .. }) && (!ap.items.is_empty() || with_looks()))
}

/// `look`, the drawn look of `object`, as it can take the object's place in an opacity mask or a
/// compound path ([`Reader::masked_looks`], [`Reader::part_looks`]). When the look itself is on `%_`
/// lines, `copies` is `None`. Otherwise the look loses its copies on those lines and keeps its text slots
/// ([`strip`]). The members are shown as `own` and `joined` say ([`show_look_members`], after
/// [`hide_copies`]). The drawn looks in `waiting` go back in their objects' places. A look kept for
/// the page comparison takes room first ([`takes_room`]). `alpha_masked` has the images whose alpha channel
/// is their opacity mask.
fn waiting_look(
    look: &Node,
    object: &Node,
    copies: Option<(&HashSet<NodeId>, &HashSet<NodeId>)>,
    (own, joined): (&HashMap<NodeId, bool>, &HashSet<NodeId>),
    waiting: &std::collections::BTreeMap<NodeId, Node>,
    alpha_masked: &HashSet<NodeId>,
) -> Node {
    let mut look = look.clone();
    if let Some((hidden, kept_type)) = copies {
        strip(&mut look, hidden, kept_type);
    }
    hide_copies(&mut look, object, transforms_copies(&object.appearance.effects), own, joined);
    show_look_members(&mut look, own, joined);
    with_looks_back(look, waiting, alpha_masked)
}

/// Can `look`, a drawn look, have the drawn looks in `waiting` of the objects in it back in their places,
/// and is there room for it then? None can take the place of an object where that would change what holds
/// it ([`takes_looks`]). What the look holds with them is worked out before any of it is copied, and taken
/// off `room` ([`Reader::looks_room`]). A look can hold an object in several places, in mask art that
/// others share, and each has a copy of the object's look, which can hold such art too. A look that is too
/// large for the room takes what is left, so that no more are gone through. `alpha_masked` has the images
/// whose alpha channel is their opacity mask.
pub(super) fn takes_room(look: &Node, waiting: &std::collections::BTreeMap<NodeId, Node>, room: &mut usize, alpha_masked: &HashSet<NodeId>) -> bool {
    if *room == 0 || !waiting.is_empty() && !takes_looks(look, waiting, alpha_masked, 0) {
        return false;
    }
    let left = room.checked_sub(weight_with_looks(look, waiting));
    *room = left.unwrap_or(0);
    left.is_some()
}

/// Can another object take the place of each object with a look in `waiting` that `n` or an opacity mask in
/// it holds, with what holds the object staying what it is? Not where the object clips its group or is a
/// part of a compound path ([`crate::import::ai::envelope::can_go`]).
fn takes_looks(n: &Node, waiting: &std::collections::BTreeMap<NodeId, Node>, alpha_masked: &HashSet<NodeId>, depth: usize) -> bool {
    let goes = |at: usize, c: &Node| crate::import::ai::envelope::can_go(n, at) || !waiting.contains_key(&c.id);
    let takes = |c: &Node| object_takes_looks(c, waiting, alpha_masked, depth + 1);
    n.extras().mask.as_deref().is_none_or(|m| takes(&m.art)) && n.children().into_iter().flatten().enumerate().all(|(at, c)| goes(at, c) && takes(c))
}

/// [`takes_looks`] for object `n`, which its look in `waiting` replaces when it has one: only the opacity
/// mask that the look takes over stays then, as [`LooksBack::object`] has it.
fn object_takes_looks(n: &Node, waiting: &std::collections::BTreeMap<NodeId, Node>, alpha_masked: &HashSet<NodeId>, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return true;
    }
    match waiting.get(&n.id) {
        Some(look) => mask_for_look(look, n, alpha_masked).is_none_or(|m| object_takes_looks(&m.art, waiting, alpha_masked, depth + 1)),
        None => takes_looks(n, waiting, alpha_masked, depth),
    }
}

/// `look`, the drawn look of warped type, as [`with_looks_back`] gives it. When its objects can't have
/// their looks in `waiting` in their places, or there is no `room` for that ([`takes_room`]), it is as it
/// was read: those objects stay, and are compared where the look comes in.
fn with_looks_in_room(look: Node, waiting: &std::collections::BTreeMap<NodeId, Node>, room: &mut usize, alpha_masked: &HashSet<NodeId>) -> Node {
    if holds_waiting(&look, waiting, 0) && takes_room(&look, waiting, room, alpha_masked) {
        return with_looks_back(look, waiting, alpha_masked);
    }
    look
}

/// `look`, the drawn look of an object, with the drawn looks in `waiting` of the objects in it back in
/// their places ([`Reader::masked_looks`]).
fn with_looks_back(look: Node, waiting: &std::collections::BTreeMap<NodeId, Node>, alpha_masked: &HashSet<NodeId>) -> Node {
    LooksBack { waiting, alpha_masked, done: HashMap::new() }.within(&look, 0).unwrap_or(look)
}

/// Is any object that `n` or an opacity mask in it holds in `waiting`?
fn holds_waiting(n: &Node, waiting: &std::collections::BTreeMap<NodeId, Node>, depth: usize) -> bool {
    let mask = n.extras().mask.as_ref().map(|m| &m.art);
    depth <= MAX_DEPTH && n.children().into_iter().flatten().chain(mask).any(|c| waiting.contains_key(&c.id) || holds_waiting(c, waiting, depth + 1))
}

/// Puts drawn looks back in the places of the objects they are the looks of ([`with_looks_back`]). What
/// holds no such object stays shared with where it was, and so does mask art that several objects share.
struct LooksBack<'a> {
    /// The looks, by the objects' ids.
    waiting: &'a std::collections::BTreeMap<NodeId, Node>,
    /// The images whose alpha channel is their opacity mask.
    alpha_masked: &'a HashSet<NodeId>,
    /// The mask art passed so far by its address, held so that no other takes it, and what it became
    /// when that is other art.
    done: HashMap<*const Node, (Arc<Node>, Option<Arc<Node>>)>,
}

impl LooksBack<'_> {
    /// `n` with the looks of the objects that it or an opacity mask in it holds in their places; `None`
    /// when there are none.
    fn within(&mut self, n: &Node, depth: usize) -> Option<Node> {
        if depth > MAX_DEPTH {
            return None;
        }
        let mask = n.extras().mask.as_deref().and_then(|m| self.art(&m.art, depth + 1));
        let children = n.children().into_iter().flatten().enumerate();
        let changed: Vec<(usize, Arc<Node>)> = children.filter_map(|(i, c)| Some((i, Arc::new(self.object(c, depth + 1)?)))).collect();
        (mask.is_some() || !changed.is_empty()).then(|| with_parts(n, mask, changed))
    }

    /// The look of `n`, in its place, with those of the objects in the object's own mask in theirs, or `n`
    /// as [`Self::within`] has it when it has no look.
    fn object(&mut self, n: &Node, depth: usize) -> Option<Node> {
        let Some(mut look) = self.waiting.get(&n.id).cloned() else { return self.within(n, depth) };
        crate::import::ai::envelope::take_place(&mut look, n, self.alpha_masked);
        Some(self.within(&look, depth).unwrap_or(look))
    }

    /// Mask art `art` as [`Self::object`] has it. It keeps its mark for a compact unlinked mask.
    fn art(&mut self, art: &Arc<Node>, depth: usize) -> Option<Arc<Node>> {
        if let Some((_, done)) = self.done.get(&Arc::as_ptr(art)) {
            return done.clone();
        }
        let mut changed = self.object(art, depth);
        if let Some(root) = changed.as_mut().filter(|_| art.extras().compact_unlinked_mask) {
            root.extras_mut().compact_unlinked_mask = true;
        }
        let changed = changed.map(Arc::new);
        self.done.insert(Arc::as_ptr(art), (art.clone(), changed.clone()));
        changed
    }
}

/// Is `object` an image, with or without an opacity mask, and `st` some Warps and Transforms on it
/// with nothing else but shadows, glows, feathers and blurs
/// ([`crate::import::ai::style::ArtStyle::image_shape`])? Such an image is read with its effects live
/// where it draws with its Warps and Transforms as its drawn look ([`look_alike`]).
fn image_shapes(object: &Node, st: &crate::import::ai::style::ArtStyle) -> bool {
    matches!(object.kind, NodeKind::Image(_)) && st.image_shape
}

/// Does `object` with `appearance` (an image's Warp or Transforms, a path's Warps or the effects on its
/// fills and strokes, a stroke with dashes aligned to corners or one centered width array, a Transform that makes copies, the effects of a group with
/// drawn looks put back in it, the fills and strokes of a group with a live blend, a live envelope or
/// an opacity mask in it, or the shadows, glows, feathers and blurs around the pieces a brush draws,
/// [`crate::import::ai::brush::as_drawn`]) draw as `look`, its drawn look, compared over all that it
/// draws, effects included ([`crate::import::ai::envelope::warped_alike`], or for copies
/// [`crate::import::ai::envelope::copied_alike`], which compares with no page), on `layer`, a layer
/// id no other node has? Both are drawn shown, opaque and in the Normal mode; an object with aligned
/// dashes that differs from a look with no opacity mask in it is compared once more without its
/// own mask, which a save writes on the object alone. A hidden look and its object are drawn with what
/// they hold shown as it is once they are ([`show_look_members`], after [`hide_copies`] for the look,
/// by `own` and `joined`). With `varied`, the differences are weighed against the pixels where it
/// shows: the stroke with a centered width array, the brush pieces, the looks put back in the group, or
/// the group's fills and strokes. Unless the look is on `%_` lines itself (`hidden`), the copies in it
/// that are on `%_` lines (`hidden_ids`) are left out, but not the text slots of `kept_type` ([`strip`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn look_alike(
    object: &Node,
    appearance: &Appearance,
    look: &Node,
    varied: Option<&WeighedStroke>,
    ids: (&HashSet<NodeId>, &HashSet<NodeId>),
    states: (&HashMap<NodeId, bool>, &HashSet<NodeId>),
    hidden: bool,
    layer: NodeId,
    shared: &crate::import::ai::envelope::Shared<'_>,
    pages: &[Rect],
    spent: &mut crate::import::ai::envelope::Spent,
) -> bool {
    let (mut live, plain) = to_compare(object, appearance, look, ids, states, hidden);
    let mut alike = |live: &Node, varied: Option<&WeighedStroke>| match crate::import::ai::transform_copies(appearance) {
        0 => crate::import::ai::envelope::warped_alike(live, &plain, varied, layer, shared, pages, spent),
        copies => crate::import::ai::envelope::copied_alike(live, &plain, copies, varied, layer, shared, spent),
    };
    if alike(&live, varied) {
        return true;
    }
    // A save writes the opacity mask of an object with aligned dashes on the object alone.
    if !crate::import::ai::aligns_dashes(appearance) || live.extras().mask.is_none() || holds_mask(&plain) {
        return false;
    }
    live.extras_mut().mask = None;
    // The pixels where a stroke with a width array shows are those without the mask too.
    let weighed = varied.and_then(|_| varied_stroke(&live, appearance));
    weighed.is_some() == varied.is_some() && alike(&live, weighed.as_ref())
}

/// Does `look`, the drawn look of `object`, hold each copy that the Transforms of the fills and strokes in
/// `appearance` make ([`crate::import::ai::envelope::draws_row_copies`])? The look is taken as
/// [`look_alike`] compares it.
pub(super) fn holds_row_copies(
    object: &Node,
    appearance: &Appearance,
    (look, hidden): (&Node, bool),
    (ids, states): (LookIds<'_>, LookStates<'_>),
) -> bool {
    use crate::import::ai::envelope::{draws_copies_of_rows, draws_row_copies};
    !draws_copies_of_rows(appearance) || draws_row_copies(appearance, &to_compare(object, appearance, look, ids, states, hidden).1)
}

/// Does `n`, or an object in it, have an opacity mask?
fn holds_mask(n: &Node) -> bool {
    n.extras().mask.is_some() || n.children().into_iter().flatten().any(|c| holds_mask(c))
}

/// `object` with `appearance`, and its drawn look `look`, as [`look_alike`] compares them.
fn to_compare(
    object: &Node,
    appearance: &Appearance,
    look: &Node,
    (hidden_ids, kept_type): (&HashSet<NodeId>, &HashSet<NodeId>),
    (own, joined): (&HashMap<NodeId, bool>, &HashSet<NodeId>),
    hidden: bool,
) -> (Node, Node) {
    let mut live = object.clone();
    live.appearance = appearance.clone().into();
    let mut plain = look.clone();
    if !hidden {
        strip(&mut plain, hidden_ids, kept_type);
    }
    hide_copies(&mut plain, object, transforms_copies(&appearance.effects), own, joined);
    // The members of a hidden object are hidden too.
    show_look_members(&mut plain, own, joined);
    show_look_members(&mut live, own, joined);
    for n in [&mut live, &mut plain] {
        (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
    }
    (live, plain)
}

/// Is `object` with `appearance` an object other than type whose Transform makes copies?
fn makes_copies(object: &Node, appearance: &Appearance) -> bool {
    slot_of(object.name.as_deref()).is_none() && crate::import::ai::transform_copies(appearance) > 0
}

/// Take the checks that comparing `object` with `appearance` with its drawn look needs: one of
/// `dash_checks` when `stroked` (it has a stroke with aligned dashes or one centered width array),
/// and one of `copy_checks` when its Transform, or one of a fill or stroke that isn't at 0% opacity,
/// makes copies. Returns whether they were left; when they weren't, none is taken.
pub(super) fn take_checks(
    object: &Node,
    appearance: &Appearance,
    stroked: bool,
    dash_checks: &mut usize,
    copy_checks: &mut crate::import::ai::CopyChecks,
) -> bool {
    let copied = makes_copies(object, appearance) || crate::import::ai::envelope::draws_copies_of_rows(appearance);
    if stroked && *dash_checks == 0 || copied && !copy_checks.take(object, appearance) {
        return false;
    }
    if stroked {
        take_dash_check(dash_checks);
    }
    true
}

/// Take one of the `dash_checks` left.
fn take_dash_check(dash_checks: &mut usize) {
    *dash_checks = dash_checks.saturating_sub(1);
    #[cfg(any(test, feature = "work-count"))]
    crate::import::ai::DASH_CHECKS_MADE.set(crate::import::ai::DASH_CHECKS_MADE.get() + 1);
}

/// Group `object` with the drawn looks of members read live back in their places, when style `st`
/// has only effects, one of which moves the outline, and is read on the group with those looks as
/// outlines in solid colors, but not on the group itself without a check ([`moves_with`],
/// [`moves_plainly`]). `None` also when no work is left to check the group against `look`, its drawn
/// look, and in a brush's art, where the group keeps its look, outlines that the brush can bend.
fn with_member_looks(
    looks: &mut MemberLooks,
    object: &Node,
    look: &Node,
    st: &crate::import::ai::style::ArtStyle,
    in_brush_art: bool,
) -> Option<PutBack> {
    let moved = st.simple && st.items.is_empty() && st.moves_outline() && matches!(object.kind, NodeKind::Group { .. });
    let plain = |n: &Node| moves_with(n, st) && moves_plainly(n, false);
    if in_brush_art || !moved || !looks.can_put_back() || plain(object) {
        return None;
    }
    looks.put_back(object, moves_of(st), !look.visible).filter(|p| plain(&p.group) && looks.can_check(look))
}

/// What the effects of style `st` that move the outline are read over, as [`moves_with`] says of
/// strokes. A stroke's outlines in its place scale with the art, as the stroke does only under a
/// Transform that scales it (Scale Strokes & Effects) by as much both ways, and never under a Free
/// Distort that does more than shift the box. A hidden effect counts too: the comparison doesn't
/// show what it would draw.
fn moves_of(st: &crate::import::ai::style::ArtStyle) -> Moves {
    let params = |id: &'static str| st.effects.iter().filter(move |e| e.id == id).map(|e| &e.params);
    let size = |p: &serde_json::Value, key: &str| p[key].as_f64().map(f64::abs);
    Moves {
        strokes: params("distort.twist").next().is_none() && !params("distort.transform").any(transform_measures),
        stroke_outlines: params("distort.freeDistort").all(shifts_box)
            && params("distort.transform").all(|p| {
                let (h, v) = (size(p, "scaleH"), size(p, "scaleV"));
                h == v && (h == Some(100.0) || p["strokes"].as_bool() == Some(true))
            }),
    }
}

/// [`look_alike`] for a group with drawn looks put back in it, which paints with solid colors only.
/// A hidden one is compared with every object in it shown, as its drawn look is. What geometry effects
/// make for the comparison is taken from `work`.
fn put_back_alike(
    put_back: &PutBack,
    appearance: &Appearance,
    look: &Node,
    copies: (&HashSet<NodeId>, &HashSet<NodeId>),
    states: (&HashMap<NodeId, bool>, &HashSet<NodeId>),
    hidden: bool,
    (layer, ppi, work): (NodeId, f64, &mut EffectWork),
) -> bool {
    let shared = Shared { patterns: &[], images: &Default::default(), brushes: &[], ppi };
    let mut spent = Spent::with_work(*work);
    let weighed = put_back.weighed(appearance, !look.visible);
    let (mut group, mut look) = (put_back.group.clone(), look.clone());
    if !look.visible {
        // With its members shown, the group no longer says that they are hidden with it. The look's
        // copies on `%_` lines are no part of what it draws ([`look_alike`]).
        if !hidden {
            strip(&mut look, copies.0, copies.1);
        }
        hide_copies(&mut look, &group, transforms_copies(&appearance.effects), states.0, states.1);
        show_members(&mut group);
    }
    let alike = look_alike(&group, appearance, &look, weighed.as_ref(), copies, states, hidden, layer, &shared, &[], &mut spent);
    *work = spent.work;
    alike
}

/// Does `appearance` show a stroke with dashes aligned to corners and path ends? Dashes that are hidden
/// or fully transparent show nothing to compare.
fn shows_aligned_dashes(appearance: &Appearance) -> bool {
    let fitted = |s: &StrokeLayer| !s.paint.is_none() && s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed());
    appearance.items.iter().any(|i| i.visible() && i.opacity() > 0.0 && matches!(i, AppearanceItem::Stroke(s) if fitted(s)))
}

/// Does `appearance`, on `object`, stroke with a brush at settings of the stroke's own, at a width that
/// varies, with art scaled proportionately or with strokes in it, or under effects that its brush is
/// checked with ([`crate::import::ai::brush::drawn_apart`], which takes `brush` and `arts`)? Not on
/// type, whose look is drawn on outlines that the object doesn't have yet.
fn brushes_apart<'a>(
    object: &Node,
    appearance: &Appearance,
    brush: impl Fn(&str) -> Option<&'a super::super::brush::BrushDraft>,
    arts: &HashMap<String, super::super::brush::BrushArt>,
) -> bool {
    let apart = |s: &StrokeLayer| super::super::brush::drawn_apart(s, &appearance.effects, &brush, arts);
    slot_of(object.name.as_deref()).is_none() && appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if apart(s)))
}

/// Do the Transforms of `appearance` make copies on `object` of a stroke that shows with a brush?
/// [`crate::import::ai::CopyChecks`] have no room for such a stroke: its copies are compared as the
/// pieces the brush draws ([`brushed_as_look`]). Not beside a stroke that shows with an arrowhead, which
/// that comparison doesn't look for on each copy.
fn copies_brushes(object: &Node, appearance: &Appearance) -> bool {
    let strokes = || {
        appearance.items.iter().filter_map(|i| match i {
            AppearanceItem::Stroke(s) if i.visible() && !s.paint.is_none() => Some(s),
            _ => None,
        })
    };
    let heads = |s: &StrokeLayer| s.brush.is_none() && (s.start_arrow.is_some() || s.end_arrow.is_some());
    makes_copies(object, appearance) && strokes().any(|s| s.brush.is_some()) && !strokes().any(heads)
}

/// Does `n`, an object of a drawn look, draw an image, or an object in it? `drawn` says which objects
/// the look draws. Effects that paths don't draw, such as shadows and blurs, are images in a look.
fn draws_image(n: &Node, drawn: &dyn Fn(&Node) -> bool) -> bool {
    drawn(n) && (matches!(n.kind, NodeKind::Image(_)) || n.children().into_iter().flatten().any(|c| draws_image(c, drawn)))
}

/// Does `object` with `appearance`, whose stroke has a brush that is checked ([`brushes_apart`]), draw as
/// `look`, its drawn look, with the pieces the brush draws ([`drawn_with_brushes`]), on a layer id no
/// other node has? The look is `hidden` when it is on `%_` lines itself, with `ids` and `states` as
/// [`look_alike`] takes them. Where Transforms make copies, the look has to hold each of them
/// ([`crate::import::ai::envelope::copies_shown`]). Where the look has images and `appearance` shadows,
/// glows, feathers or blurs, both are also compared over filled areas on the ids `backdrop`, which show
/// their blend modes ([`crate::import::ai::envelope::alike_over_backdrop`]). What the effects make of
/// the outline that the brush draws along, and what the brush draws, are taken from `left`; what other
/// geometry effects make for the comparison, those in pattern tiles and in the look, is taken from `work`.
fn brushed_as_look(
    (object, look, hidden): (&Node, &Node, bool),
    appearance: &Appearance,
    paints: &StylePaints<'_>,
    (ids, states): (LookIds<'_>, LookStates<'_>),
    ((layer, backdrop), shared): ((NodeId, [NodeId; 2]), &Shared<'_>),
    (left, work): (&mut super::super::brush::ChecksLeft, &mut EffectWork),
) -> bool {
    // The look is compared opaque, so its own opacity hides none of its images.
    let imaged = left.paths > 0
        && left.work > 0
        && appearance.effects.iter().any(|e| e.visible && !vectorcraft_effects::is_geometry(&e.id))
        && draws_image(look, &|n| paints.drawn_in(look, n) && (n.opacity > 0.0 || n.id == look.id));
    let sources = (paints.sections, paints.art);
    let live = drawn_with_brushes((object, look), (appearance, imaged), |name| paints.brush(name), sources, layer, left);
    let Some(mut live) = live else { return false };
    let mut look = look.clone();
    // The brush's pieces are without them too.
    super::super::brush::without_points(&mut look);
    if !look.visible {
        // The look's copies on `%_` lines are no part of what it draws.
        if !hidden {
            strip(&mut look, ids.0, ids.1);
        }
        let mut shown = look.clone();
        show_look_members(&mut shown, states.0, states.1);
        // Where the look doesn't say which of its objects have a state of their own, the hidden objects in
        // a brush's art are shown in it once it is, so they are in its pieces too.
        if !holds_hidden(&shown) {
            live.each_group(show_members);
        }
    }
    let weighed = live.weighed();
    let group = &live.group;
    let mut spent = Spent::with_work(*work);
    let alike = look_alike(group, &group.appearance, &look, weighed.as_ref(), ids, states, hidden, layer, shared, &[], &mut spent)
        && live.copies.as_ref().is_none_or(|parts| {
            let (whole, plain) = to_compare(group, &group.appearance, &look, ids, states, hidden);
            crate::import::ai::envelope::copies_shown(&whole, &plain, parts, weighed.as_ref(), layer, shared, &mut spent).is_some()
        })
        && (!imaged || {
            let (whole, plain) = to_compare(group, &group.appearance, &look, ids, states, hidden);
            crate::import::ai::envelope::alike_over_backdrop(&whole, &plain, (layer, backdrop), shared, &mut spent)
        });
    *work = spent.work;
    alike
}

/// `object` as it draws with `appearance` ([`crate::import::ai::brush::as_drawn`], which takes `brush`
/// and `sources`), to compare with `look`, its drawn look, on the layer `layer`. The shadows, glows,
/// feathers and blurs of `appearance` are drawn only when the look has images (`imaged`), as only
/// images can show them. `None` when `left` has no path or work left for it.
fn drawn_with_brushes<'a>(
    (object, look): (&Node, &Node),
    (appearance, imaged): (&Appearance, bool),
    brush: impl Fn(&str) -> Option<&'a super::super::brush::BrushDraft>,
    sources: (&HashMap<String, Node>, &HashMap<String, super::super::brush::BrushArt>),
    layer: NodeId,
    left: &mut super::super::brush::ChecksLeft,
) -> Option<super::super::brush::Drawn> {
    // Taking raster effects off a vector look cannot validate the path's outline-dependent effects.
    if super::super::brush::refuses_outline_effects(&appearance.effects, true) {
        return None;
    }
    left.paths = left.paths.checked_sub(1)?;
    #[cfg(test)]
    super::super::brush::BRUSH_CHECKS_MADE.set(super::super::brush::BRUSH_CHECKS_MADE.get() + 1);
    let first = NodeId(layer.0.wrapping_add(1));
    let room = left.work.min(super::super::brush::max_draw_work().path);
    let mut rest = room;
    let shown = if imaged { appearance.clone() } else { super::super::brush::reshaping_only(appearance) };
    let live = super::super::brush::as_drawn(object, &shown, brush, sources, first, &mut rest);
    left.work -= room - rest;
    let mut live = live?;
    // The object's mask counts only where the look has one too: a look can be written without the
    // mask the object has on its `%_` lines.
    if look.extras().mask.is_some()
        && let Some(mask) = &object.extras().mask
    {
        live.each_group(|group| group.extras_mut().mask = Some(mask.clone()));
    }
    Some(live)
}

/// Group `object` as it is compared with `look`, its drawn look, when its own fills and strokes paint
/// something there other than its members' own outlines ([`Outline`]) or its look has an opacity mask
/// that is on, which the group may not have, and `None` otherwise. A hidden one shows what it holds as
/// its look does then ([`show_look_members`], by `own` and `joined`), and it has the look's isolation
/// and knockout, which the file writes there. The objects of the look in `copies` aren't drawn with it.
fn group_as_shown(object: &Node, look: &Node, (own, joined): (&HashMap<NodeId, bool>, &HashSet<NodeId>), copies: &HashSet<NodeId>) -> Option<Node> {
    if !matches!(object.kind, NodeKind::Group { .. }) || slot_of(object.name.as_deref()).is_some() {
        return None;
    }
    let mut group = object.clone();
    if !look.visible {
        group.visible = false;
        show_look_members(&mut group, own, joined);
    }
    let plain = members_outline(&group, 0) == Outline::Own;
    if plain && !mask_shows(look, !look.visible, copies, 0) {
        return None;
    }
    (group.isolate, group.knockout, group.knockout_shape) = (look.isolate, look.knockout, look.knockout_shape);
    // The group's own opacity mask can be written on the group and not on its look: it masks both. Over
    // plain members the look has a mask on something in it, which can be the group's.
    if !plain && look.extras().mask.is_none() && group.extras().mask.is_some() {
        group.extras_mut().mask = None;
    }
    Some(group)
}

/// Can `group` ([`group_as_shown`]) and `look`, its drawn look, be compared ([`comparable`])? The
/// copies in the look that are on `%_` lines (`hidden_ids`) don't count, unless the look is on them
/// itself (`hidden`).
fn comparable_with(group: &Node, look: &Node, hidden: bool, hidden_ids: &HashSet<NodeId>) -> bool {
    let none = HashSet::new();
    let members = |n: &Node, all: bool, copies: &HashSet<NodeId>| {
        let masked = n.extras().mask.as_ref().filter(|m| !m.disabled);
        masked.is_none_or(|m| comparable(&m.art, all, copies, true, 0))
            && n.children().into_iter().flatten().all(|c| comparable(c, all, copies, masked.is_some(), 1))
    };
    members(group, false, &none) && members(look, !look.visible, if hidden { &none } else { hidden_ids })
}

/// Put the drawn art `drawn` lists for the live envelopes in `n` in their places, as the import does
/// when the envelopes don't draw as the page ([`super::Structure::envelopes_drawn`]), with the
/// envelopes' own properties. Whether `n` has one.
fn draw_envelopes(n: &mut Node, drawn: &[(NodeId, Node)]) -> bool {
    let mut any = false;
    for c in n.children_mut().into_iter().flatten() {
        if matches!(c.kind, NodeKind::Envelope { .. }) {
            if let Some((_, art)) = drawn.iter().rev().find(|(id, _)| *id == c.id) {
                *c = Arc::new(drawn_as(c, art));
                any = true;
            }
        } else if c.children().is_some() {
            let mut inner = Node::clone(c);
            if draw_envelopes(&mut inner, drawn) {
                *c = Arc::new(inner);
                any = true;
            }
        }
    }
    any
}

/// [`look_alike`] for `group` ([`group_as_shown`]) with its own fills and strokes in `appearance`. The
/// differences are weighed against the pixels where those show, so a group keeps its drawn look when
/// they paint nothing that can be seen. What geometry effects make for the comparison is taken from
/// `work`.
#[allow(clippy::too_many_arguments)]
fn painted_alike(
    group: &Node,
    appearance: &Appearance,
    look: &Node,
    copies: (&HashSet<NodeId>, &HashSet<NodeId>),
    states: (&HashMap<NodeId, bool>, &HashSet<NodeId>),
    hidden: bool,
    (layer, shared): (NodeId, &Shared<'_>),
    work: &mut EffectWork,
) -> bool {
    // The group with its own paint at `share` of its opacity, and the effects that reshape it.
    let painted = |share: f32| {
        let mut appearance = appearance.clone();
        appearance.effects.retain(|e| vectorcraft_effects::is_geometry(&e.id));
        for item in &mut appearance.items {
            match item {
                AppearanceItem::Fill(f) => f.opacity *= share,
                AppearanceItem::Stroke(s) => s.opacity *= share,
            }
        }
        let mut n = group.clone();
        n.appearance = appearance.into();
        (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
        n
    };
    // An outline has no width to be told apart in the comparison.
    let paints = appearance.items.iter().any(|i| i.visible() && !i.paint().is_none());
    let weighed = paints.then(|| WeighedStroke { with: painted(0.5), without: painted(0.0), least: f64::INFINITY });
    let mut spent = Spent::with_work(*work);
    let alike = look_alike(group, appearance, look, weighed.as_ref(), copies, states, hidden, layer, shared, &[], &mut spent);
    *work = spent.work;
    alike
}

/// Does [`look_alike`] show all that `n` draws, but for type with no opacity mask, which draws on
/// neither side? A symbol's art isn't in the comparison, and type isn't made until the file is read:
/// type in an opacity mask, or under one, can't be compared. With `all`, hidden objects count too.
/// The objects in `copies` don't.
fn comparable(n: &Node, all: bool, copies: &HashSet<NodeId>, masked: bool, depth: usize) -> bool {
    let slot = slot_of(n.name.as_deref()).is_some();
    if (!all && !n.visible) || (copies.contains(&n.id) && !slot) {
        return true;
    }
    let mask = n.extras().mask.as_ref().filter(|m| !m.disabled);
    let masked = masked || mask.is_some();
    depth <= MAX_DEPTH
        && !matches!(n.kind, NodeKind::SymbolInstance { .. })
        && !(masked && slot)
        && mask.is_none_or(|m| comparable(&m.art, all, copies, true, depth + 1))
        && n.children().into_iter().flatten().all(|c| comparable(c, all, copies, masked, depth + 1))
}

/// Does an object's drawn look `look` draw something, a hidden one once it is shown, as
/// [`look_alike`] takes it? The copies in it that are on `%_` lines don't count, unless the look is on
/// them itself (`hidden`).
fn draws_once_shown(
    look: &Node,
    hidden: bool,
    (hidden_ids, kept_type): (&HashSet<NodeId>, &HashSet<NodeId>),
    (own, joined): (&HashMap<NodeId, bool>, &HashSet<NodeId>),
) -> bool {
    let none = HashSet::new();
    let copies = if hidden { &none } else { hidden_ids };
    if look.visible {
        return draws(look, copies);
    }
    let mut shown = look.clone();
    if !hidden {
        strip(&mut shown, hidden_ids, kept_type);
    }
    show_look_members(&mut shown, own, joined);
    draws(&shown, copies)
}

/// `look`, a group, with nothing in it.
fn emptied(look: &Node) -> Node {
    let mut empty = look.clone();
    if let Some(children) = empty.children_mut() {
        children.clear();
    }
    empty
}

/// Can a stroke with one centered width array, on `object` with style `st`, be checked against its
/// drawn look: is it on a path or a compound path, outside a brush's art, with one left of the
/// checks it takes? `dashes` and `moves` are what is left of [`Reader::dash_checks`] and
/// [`Reader::move_checks`]; an object whose effect moves more than its outline takes the latter.
fn can_check_widths(object: &Node, st: &crate::import::ai::style::ArtStyle, in_brush_art: bool, (dashes, moves): (usize, usize)) -> bool {
    let moving = st.moves_outline() && !moves_plainly(object, paints_gradient(st));
    let left = if moving { moves } else { dashes };
    matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !in_brush_art && left > 0
}

/// Is `object` a symbol instance in a symbol's art? It keeps its drawn look: whether the file has the
/// symbol it names is known only once all symbols are read ([`Reader::check_symbols`]).
fn unresolved_instance(object: &Node, in_symbol: bool) -> bool {
    in_symbol && matches!(object.kind, NodeKind::SymbolInstance { .. })
}

/// The one shown variable-width stroke of `appearance` on `object`, for [`look_alike`].
/// `None` when it has none or more than one, or when the stroke's widths would not show even with
/// nothing past it in the comparison ([`WeighedStroke::new`]).
pub(super) fn varied_stroke(object: &Node, appearance: &Appearance) -> Option<WeighedStroke> {
    let mut varied = appearance.items.iter().enumerate().filter_map(|(at, i)| match i {
        AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => s.profile.as_ref().map(|p| (at, s.width * p.widest())),
        _ => None,
    });
    let (Some((at, width)), None) = (varied.next(), varied.next()) else { return None };
    WeighedStroke::new(object, appearance, at, width)
}

/// Give `art`, the drawn art of envelope `object`, the envelope's appearance. Art that is one path keeps
/// its own fills and strokes under an appearance without any.
fn take_drawn_appearance(art: &mut Node, object: &Node) {
    if matches!(art.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && object.appearance.items.is_empty() {
        art.appearance.effects = object.appearance.effects.clone();
    } else {
        art.appearance = object.appearance.clone();
    }
}

/// Give the drawn art of envelope `object`, the last of `drawn` ([`super::Structure::envelopes_drawn`])
/// when it is one, the appearance and transparency `object` took from its art style and look: the art
/// may take the envelope's place again.
fn style_drawn_envelope(drawn: &mut [(NodeId, Node)], object: &Node) {
    let Some((id, art)) = drawn.last_mut() else { return };
    if *id == object.id {
        take_drawn_appearance(art, object);
        (art.opacity, art.blend, art.isolate, art.knockout, art.knockout_shape) =
            (object.opacity, object.blend, object.isolate, object.knockout, object.knockout_shape);
    }
}

/// Add `object`, read with its art style, to `instances` ([`super::Structure::restyled_instances`]) when
/// it is a visible symbol instance or a group that shows one, and so is its drawn look `look`, which
/// `shows`: the box of an instance is known only with its symbol's art. A look without one has its own
/// box left out alone, so an instance drawn elsewhere is still compared with the page. A member at 0%
/// opacity shows no instance; `object`'s own opacity is its look's.
fn note_instance(instances: &mut Vec<NodeId>, object: &Node, look: &Node, shows: bool) {
    fn shows_instance(n: &Node) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { .. } => true,
            NodeKind::Group { children, .. } => children.iter().any(|c| c.visible && c.opacity > 0.0 && shows_instance(c)),
            _ => false,
        }
    }
    if shows && object.visible && shows_instance(object) && shows_instance(look) {
        instances.push(object.id);
    }
}

/// Is `object` a group of `partly_read` ([`Reader::partly_read`]) whose style `st` has fills or
/// strokes? They paint the members' outlines, which not all that is in it came in with, so it keeps
/// its drawn look.
fn paints_partly(object: &Node, st: &crate::import::ai::style::ArtStyle, partly_read: &HashSet<NodeId>) -> bool {
    matches!(object.kind, NodeKind::Group { .. })
        && slot_of(object.name.as_deref()).is_none()
        && !st.items.is_empty()
        && partly_read.contains(&object.id)
}

/// Can group `object` take style `st`'s own fills and strokes? A group (not a clipping group or a
/// compound shape) whose style is one fill and one stroke at most in solid colors, the stroke
/// without a brush: they paint every member's outline, below or above the members as the style's
/// contents row says, as a group's own fills and strokes do here
/// ([`vectorcraft_effects::member_shapes`]). A gradient or a pattern on a group lies across
/// the group in a way its drawn look doesn't say, so such a group keeps its drawn look. So does one
/// with a member that has no outline for those paints ([`outline_in_group`]), and one whose style
/// hides its contents, which a group here always shows. The caller checks a group with what is
/// [`Outline::Checked`] in it ([`painted_alike`]).
fn group_paints(object: &Node, st: &crate::import::ai::style::ArtStyle) -> bool {
    use crate::import::ai::style::StyleItem;
    let solid = |p: &Paint| matches!(p, Paint::None | Paint::Solid { .. });
    st.simple
        && !st.contents_hidden
        && matches!(object.kind, NodeKind::Group { clip: false, .. })
        && !object.is_compound_shape()
        && st.items.iter().all(|i| matches!(i, StyleItem::Fill(p) | StyleItem::Stroke { brush: None, pattern: None, paint: p, .. } if solid(p)))
        && members_outline(object, 0) != Outline::Missing
}

/// What a group's own fills and strokes paint of a member ([`outline_in_group`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Outline {
    /// The outline that the member draws along.
    Own,
    /// The pieces of a live blend or envelope, or the outline of an object whose opacity mask doesn't
    /// mask the group's paint. The drawn look tells whether the file paints them so.
    Checked,
    /// Not what the member draws.
    Missing,
}

/// The [`Outline`] of all that is in group or other container `n` together. A clipping group is
/// painted along its clipping path alone, so what it clips counts only for its blends and envelopes.
fn members_outline(n: &Node, depth: usize) -> Outline {
    let clip = n.clipping_path_index();
    let member = |(i, c): (usize, &Arc<Node>)| {
        if clip.is_none_or(|clip| i == clip) {
            outline_in_group(c, depth + 1)
        } else if holds_live(c, depth + 1) {
            Outline::Checked
        } else {
            Outline::Own
        }
    };
    n.children().into_iter().flatten().enumerate().map(member).max().unwrap_or(Outline::Own)
}

/// What the own fills and strokes of a group paint of `n`, a member of it: its own outline for a
/// path, a compound path, type or a group (a text object's slot is one) with no opacity mask that is
/// on and no visible effect that reshapes it, on itself or on one fill or stroke, where that is so
/// of all that is in it too, to [`MAX_DEPTH`]. A symbol instance, an image and a mesh have no outline
/// there. A hidden member is neither drawn nor painted.
fn outline_in_group(n: &Node, depth: usize) -> Outline {
    let reshapes = |e: &vectorcraft_doc::Effect| e.visible && !vectorcraft_effects::is_raster(&e.id) && !vectorcraft_effects::is_adjustment(&e.id);
    if !n.visible {
        return Outline::Own;
    }
    if depth > MAX_DEPTH || n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).any(reshapes) {
        return Outline::Missing;
    }
    let itself = if n.extras().mask.as_ref().is_some_and(|m| !m.disabled) { Outline::Checked } else { Outline::Own };
    match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Group { .. } => itself.max(members_outline(n, depth)),
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } => Outline::Checked,
        _ => Outline::Missing,
    }
}

/// Is `n` a blend or an envelope that shows, or does it hold one?
fn holds_live(n: &Node, depth: usize) -> bool {
    n.visible
        && (depth > MAX_DEPTH
            || matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. })
            || n.children().into_iter().flatten().any(|c| holds_live(c, depth + 1)))
}

/// The effects a freeform gradient is read beside: they draw around or over the object's own outline.
const KEEPS_OUTLINE: [&str; 4] = ["stylize.dropShadow", "stylize.innerGlow", "stylize.outerGlow", "stylize.feather"];

/// The outline of path or compound path `object`, all its subpaths together, and its fill rule.
/// `None` for another object.
fn whole_path(object: &Node) -> Option<(PathData, FillRule)> {
    match &object.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
        }
        _ => None,
    }
}

/// Freeform gradient `fill` on `object`, whose style has `effects`: placed by the object's own
/// outline. `None` beside an effect that draws another one, where the place that the file has the
/// gradient at isn't known, and on an object turned in art written y down, as a symbol's is, where
/// which way it is turned isn't known.
fn placed_freeform(
    object: &Node,
    fill: &crate::import::ai::style::freeform::FreeformFill,
    effects: &[vectorcraft_doc::Effect],
    paints: &StylePaints,
) -> Option<Paint> {
    let turned_y_down = paints.turn != 0.0 && paints.space.determinant() > 0.0;
    if turned_y_down || !effects.iter().all(|e| KEEPS_OUTLINE.contains(&e.id.as_str())) {
        return None;
    }
    let (path, _) = whole_path(object)?;
    fill.placed(&path, paints.turn)
}

/// Show what `look` (a hidden object's drawn look, or what a hidden envelope or blend is made of)
/// holds where the state that hides the object hides that too, so that showing the object shows what
/// it draws. `1 Xw` before a group lasts through the group until another `Xw`: a group whose members
/// are all hidden has them hidden by it, and in one with a member that shows, the members have states
/// of their own, which stay. Members in `own` ([`Reader::own_states`]) get the state there, and what
/// they hold stays as it is; those in `joined` ([`Reader::joined_hidden`]) count as hidden. The
/// groups and blends in `look` are looked into while all beside them are hidden too, to the depth
/// the reader nests them; a live envelope's contents show already. A live blend shows its key objects
/// whether they are hidden or not, so what each key of a hidden blend holds is looked into as if the
/// key were hidden.
pub(crate) fn show_look_members(look: &mut Node, own: &HashMap<NodeId, bool>, joined: &HashSet<NodeId>) {
    let hidden = |n: &Node| !n.visible || joined.contains(&n.id);
    if !hidden(look) || own.contains_key(&look.id) {
        return;
    }
    let keys = matches!(look.kind, NodeKind::Blend { .. });
    // Clipping paths made one are a compound path; those of the file hold shown subpaths.
    let (NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } | NodeKind::Blend { children, .. }) = &mut look.kind else {
        return;
    };
    if !keys && !children.iter().all(|c| hidden(c)) {
        return;
    }
    for c in children {
        let c = Arc::make_mut(c);
        c.visible &= !keys;
        show_look_members(c, own, joined);
        c.visible = keys || own.get(&c.id).copied().unwrap_or(true);
    }
}

/// The look of a group whose Transform makes copies can hold the group's members in groups that the
/// object doesn't have, one for each copy, written as shown. Where the state that hides `object`, a
/// group with such a Transform (`copied`, [`transforms_copies`]), hides all its members, and its drawn
/// look `look` holds nothing but hidden objects and such groups, hide those groups too, for
/// [`show_look_members`] to show with what they hold. Any other look stays as it is, and so does that
/// of an object with a shown group of its own that holds only hidden objects.
fn hide_copies(look: &mut Node, object: &Node, copied: bool, own: &HashMap<NodeId, bool>, joined: &HashSet<NodeId>) {
    if !copied || !hides_members(object, own, joined) || has_shown_group_of_hidden(object, joined) {
        return;
    }
    let mut hidden = look.clone();
    hide_added_groups(&mut hidden, own, joined);
    if hides_members(&hidden, own, joined) {
        *look = hidden;
    }
}

/// Does the state that hides group `n` hide all its members too, as [`show_look_members`] takes it?
fn hides_members(n: &Node, own: &HashMap<NodeId, bool>, joined: &HashSet<NodeId>) -> bool {
    !n.visible && !own.contains_key(&n.id) && holds_hidden_only(n, joined)
}

/// Is `n` a group with members, all of them hidden (those in `joined` count as hidden)?
fn holds_hidden_only(n: &Node, joined: &HashSet<NodeId>) -> bool {
    let NodeKind::Group { children, .. } = &n.kind else { return false };
    !children.is_empty() && children.iter().all(|c| !c.visible || joined.contains(&c.id))
}

/// Is there a hidden object in `n`, at any depth?
fn holds_hidden(n: &Node) -> bool {
    n.children().into_iter().flatten().any(|c| !c.visible || holds_hidden(c))
}

/// Is there a shown group in `n`, at any depth, that holds only hidden objects? Those in `joined`
/// count as hidden.
fn has_shown_group_of_hidden(n: &Node, joined: &HashSet<NodeId>) -> bool {
    let shown = |c: &Node| c.visible && !joined.contains(&c.id);
    n.children().into_iter().flatten().any(|c| (shown(c) && holds_hidden_only(c, joined)) || has_shown_group_of_hidden(c, joined))
}

/// Hide the shown groups in `look` that hold only hidden objects or such groups, or nothing, apart
/// from text slots. `look` is the drawn look of a group whose members are all hidden, so the group
/// has no shown member that one of them could draw. What a hidden object holds isn't looked into, and
/// a group in `own` keeps its state.
fn hide_added_groups(look: &mut Node, own: &HashMap<NodeId, bool>, joined: &HashSet<NodeId>) {
    let NodeKind::Group { children, .. } = &mut look.kind else { return };
    for c in children {
        let slot = slot_of(c.name.as_deref()).is_some();
        if c.visible && !slot && matches!(c.kind, NodeKind::Group { .. }) && !own.contains_key(&c.id) {
            let c = Arc::make_mut(c);
            hide_added_groups(c, own, joined);
            let empty = c.children().is_some_and(|c| c.is_empty());
            c.visible = !empty && !holds_hidden_only(c, joined);
        }
    }
}

/// What [`placed_paints`] keys a pattern's name with, apart from the gradients' names.
const PATTERN_KEY: &str = "\u{1}pattern ";

/// Is drawn look `look` an image, or a group (at depth `depth`) of nothing but images?
fn only_images(look: &Node, depth: usize) -> bool {
    match &look.kind {
        NodeKind::Image(_) => true,
        NodeKind::Group { children, .. } if depth < MAX_DEPTH => !children.is_empty() && children.iter().all(|c| only_images(c, depth + 1)),
        _ => false,
    }
}

/// The gradients and patterns of a drawn look, by name ([`placed_paints`]).
struct LookPlacements {
    /// Where the look has each.
    placed: HashMap<String, Paint>,
    /// Those it places in more than one way, as the topmost that draws has each, or the topmost where
    /// none does.
    moved: HashMap<String, Paint>,
    /// Those it draws, not only on copies, hidden objects and objects, fills and strokes that are
    /// hidden or at 0% opacity, each at the one place where it draws it (`None`: at more than one).
    /// A gradient on a stroke alone is placed by them.
    drawn: HashMap<String, Option<Paint>>,
}

/// Where `look`, the drawn look of an object with style `st`, has its gradients and patterns. A style's
/// gradients are written in a space of the object's bounds that isn't documented; its drawn look has
/// each where the app placed it. `stacked` is for several fills and strokes, `as_look` for Zig Zag
/// with a look that draws.
fn look_placements(look: &Node, st: &crate::import::ai::style::ArtStyle, paints: &StylePaints, stacked: bool, as_look: bool) -> LookPlacements {
    use crate::import::ai::style::StyleItem;
    let none = HashSet::new();
    let copies = paints.copies.unwrap_or(&none);
    let (mut placed, mut moved) = (HashMap::new(), HashMap::new());
    placed_paints(look, &mut placed, &mut moved, stacked, &|n: &Node| paints.drawn_in(look, n), &|_| true, 0);
    // Nothing at 0% opacity in the look draws. The look's own opacity is the object's.
    let (mut shown, mut shown_moved) = (HashMap::new(), HashMap::new());
    let shows = |n: &Node| paints.drawn_in(look, n) && (n.id == look.id || n.opacity > 0.0);
    // Only a gradient on a stroke and what the look places in more than one way are looked up there.
    if !moved.is_empty() || st.items.iter().any(|i| matches!(i, StyleItem::Stroke { paint: Paint::Gradient(_), .. })) {
        placed_paints(look, &mut shown, &mut shown_moved, stacked, &shows, &item_shows, 0);
    }
    // The topmost of several is the topmost that draws, where one does.
    for (key, top) in &mut moved {
        if let Some(paint) = shown_moved.get(key).or_else(|| shown.get(key)) {
            top.clone_from(paint);
        }
    }
    let one_place = |(key, paint)| {
        let one = !shown_moved.contains_key(&key);
        (key, one.then_some(paint))
    };
    let drawn = shown.into_iter().map(one_place).collect();
    // What the look only has on copies and hidden objects is placed as they have it, except under
    // Zig Zag and for a stack when the look draws something: only a fill or stroke the style turns off, which
    // a look doesn't draw, is then placed so. Where the look draws one of the others, its copies and
    // hidden objects don't say whether it lies at more than one place.
    let only_off = as_look || (stacked && draws_as_shown(look, copies));
    let turned_off: HashSet<String> = st
        .items
        .iter()
        .zip(&st.looks)
        .filter(|(_, l)| only_off && !l.visible)
        .filter_map(|(i, _)| match i {
            StyleItem::Gradient { name: Some(n), .. } => Some(paints.names.get(Global::Gradient, n).to_string()),
            StyleItem::Stroke { paint: Paint::Gradient(g), gradient_mode: StrokeGradientMode::Within, .. } => {
                g.swatch.as_deref().map(|n| paints.names.get(Global::Gradient, n).to_string())
            }
            StyleItem::Pattern { name, .. } => Some(format!("{PATTERN_KEY}{}", paints.names.get(Global::Pattern, name))),
            _ => None,
        })
        .collect();
    if !only_off || !turned_off.is_empty() {
        let (mut every, mut every_moved) = (HashMap::new(), HashMap::new());
        placed_paints(look, &mut every, &mut every_moved, stacked, &|_| true, &|_| true, 0);
        for (key, paint) in every {
            if only_off && !turned_off.contains(&key) {
                continue;
            }
            if let Some(top) = every_moved.remove(&key).filter(|_| only_off || !placed.contains_key(&key)) {
                moved.insert(key.clone(), top);
            }
            placed.entry(key).or_insert(paint);
        }
    }
    LookPlacements { placed, moved, drawn }
}

/// Gradient `name`, which the drawn look doesn't have (hidden, say): fitted to the object's bounds at
/// `angle` (art space turns counter-clockwise, as the document's angles do), linked to its swatch as
/// one that the look has is.
fn fitted_gradient(name: &str, angle: f64, paints: &StylePaints) -> Option<Paint> {
    let mut paint = named_gradient(name, angle, paints.gradients)?;
    if let Paint::Gradient(g) = &mut paint {
        g.swatch = Some(paints.names.get(Global::Gradient, name).to_string());
    }
    Some(paint)
}

/// The settings of its own that a stroke of style `st` with brush `name` at `settings` has on `object`,
/// `None` when it doesn't draw as the object's look. It draws so only with the brush the Brushes panel
/// keeps under that name, at the object's settings, on a path, a compound path or type (an image draws
/// no stroke). An Art brush is read on a path or a compound path, and on type with no effects, where
/// the caller compares what it draws with the look. A brush at settings of the stroke's own or a width
/// that varies (`varies`) is read on a path or a compound path. The caller compares the pieces such a
/// brush draws under effects with the look.
fn brush_settings(
    object: &Node,
    st: &crate::import::ai::style::ArtStyle,
    name: &str,
    settings: &super::super::brush::PathBrush,
    varies: bool,
    paints: &StylePaints,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let own = super::super::brush::own_settings(paints.brush(name)?, settings, paints.art)?;
    let path_only = !own.is_empty() || varies;
    let art = matches!(settings, super::super::brush::PathBrush::Art(_));
    let on_a_path = matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let on_type = slot_of(object.name.as_deref()).is_some();
    let draws = on_a_path || (on_type && !path_only && (!art || st.effects.is_empty()));
    draws.then_some(own)
}

/// Is `paint`, laid out as `mode` on a stroke, a gradient that the file runs as VectorCraft does,
/// whatever the drawn look holds: a linear one along the stroke, at no angle? In a file it runs over the
/// length of the path from its start. How a file draws a radial one or one at an angle there, and from
/// which edge one runs across a stroke, isn't known.
fn runs_along(paint: &Paint, mode: StrokeGradientMode) -> bool {
    let linear =
        |g: &vectorcraft_color::gradient::GradientPaint| g.gradient.kind == vectorcraft_color::gradient::GradientKind::Linear && g.angle == 0.0;
    mode == StrokeGradientMode::Along && matches!(paint, Paint::Gradient(g) if linear(g))
}

/// Gradient `g` of a style's stroke, laid out as `mode`. Within the stroke, it is placed as the drawn
/// look `look` has it (`placements`, from [`look_placements`]), else fitted at its angle. Along or
/// across the stroke, the path places it and the look, which draws it as a mesh or an image, doesn't:
/// a stroke that shows takes it only on a path or compound path (`stacked`) and where
/// [`runs_along`]. `shows`: the stroke isn't hidden. `None` when where the file has it isn't known.
fn stroke_gradient(
    g: &vectorcraft_color::gradient::GradientPaint,
    mode: StrokeGradientMode,
    (shows, stacked): (bool, bool),
    look: &Node,
    LookPlacements { placed, moved, drawn }: &LookPlacements,
    paints: &StylePaints,
) -> Option<Paint> {
    let name = g.swatch.as_deref()?;
    let none = HashSet::new();
    let copies = paints.copies.unwrap_or(&none);
    // Paths without paint have bounds, and a look of them alone draws nothing unless a group paints them.
    let look_draws = || draws_opaque(look, copies, !look.visible);
    if mode != StrokeGradientMode::Within {
        // The look is gone through only for a stroke that needs it.
        let taken = |paint: &Paint| !shows || (stacked && runs_along(paint, mode)) || !look_draws();
        return fitted_gradient(name, g.angle, paints).filter(taken);
    }
    let shown = paints.names.get(Global::Gradient, name);
    // At more than one place in the look, which one is the stroke's isn't known. A stroke that shows is
    // among what the look draws: what the look has elsewhere at 0% opacity isn't the stroke's.
    if shows && let Some(place) = drawn.get(shown) {
        return place.clone();
    }
    if moved.contains_key(shown) {
        return None;
    }
    match placed.get(shown) {
        // A copy or a hidden object says nothing of a stroke that shows beside what the look draws.
        Some(p) if !shows || !look_draws() => Some(p.clone()),
        // A stroke that shows has its gradient in the look, unless the look draws it another way (as an
        // image, say) or draws nothing (type of spaces).
        _ if shows && look_draws() => None,
        _ => fitted_gradient(name, g.angle, paints),
    }
}

/// The gradients of the fills and strokes of style `st`, but those along or across a stroke
/// ([`crate::import::ai::style::StyleItem::placed_gradient`]), by their place in it, that several of them
/// paint with or that a Transform moves, each where type with the drawn look `look` has it
/// ([`type_gradient_places`]): none for an object that isn't type (`slot`). `None` when the look
/// doesn't tell where one is.
fn type_gradients(look: &Node, st: &crate::import::ai::style::ArtStyle, paints: &StylePaints, slot: bool) -> Option<HashMap<usize, Paint>> {
    let mut out = HashMap::new();
    if !slot {
        return Some(out);
    }
    let mut named: Vec<(&str, Vec<usize>)> = vec![];
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (n, name) in st.items.iter().enumerate().filter_map(|(n, i)| i.placed_gradient().map(|name| (n, name))) {
        let name = paints.names.get(Global::Gradient, name);
        let i = *at.entry(name).or_insert(named.len());
        if i == named.len() {
            named.push((name, vec![]));
        }
        if let Some((_, rows)) = named.get_mut(i) {
            rows.push(n);
        }
    }
    let gradients = named.iter().map(|(_, rows)| (rows.len(), rows.iter().filter_map(|n| st.looks.get(*n)).flat_map(|l| &l.effects)));
    if gradient_rows_to_place(&st.effects, gradients)? == 0 {
        return Some(out);
    }
    // The look is at the art's scale (a Large Canvas copy's is up), and the effects at the file's.
    let k = paints.space.determinant().abs().sqrt();
    let at_scale = |effects: &[Effect]| {
        let mut effects = effects.to_vec();
        if k.is_finite() && k > 0.0 && (k - 1.0).abs() > 1e-9 {
            effects.iter_mut().for_each(|e| vectorcraft_effects::scale_effect(e, k));
        }
        effects
    };
    let effects = at_scale(&st.effects);
    let shows = |n: &Node| paints.drawn_in(look, n) && (n.id == look.id || n.opacity > 0.0);
    for (name, rows) in named {
        let own: Vec<Vec<Effect>> = rows.iter().map(|n| st.looks.get(*n).map_or_else(Vec::new, |l| at_scale(&l.effects))).collect();
        let mut sharing = Vec::with_capacity(rows.len());
        for (n, effects) in rows.iter().zip(&own) {
            let (fill, drawn) = match st.items.get(*n) {
                Some(crate::import::ai::style::StyleItem::Stroke { width, .. }) => (false, line_width(*width) > 0.0),
                _ => (true, true),
            };
            let shown = drawn && st.looks.get(*n).is_none_or(|l| l.visible && l.opacity > 0.0);
            sharing.push(GradientRow { fill, shown, effects });
        }
        // A file may define a name again: with other stops it is another gradient.
        let is = |g: &vectorcraft_color::gradient::GradientPaint| g.swatch.as_deref() == Some(name);
        let look = GradientLook { look, drawn: &shows, is: &is, alike: &|a, b| a.gradient == b.gradient, framed: paints.framed };
        match type_gradient_places(look, &effects, &sharing) {
            GradientPlaces::AsDrawn => {}
            GradientPlaces::Unknown => return None,
            GradientPlaces::At(places) => out.extend(rows.into_iter().zip(places.into_iter().map(|g| Paint::Gradient(Box::new(g))))),
        }
    }
    Some(out)
}

/// How [`styled_stroke`] places a pattern, by its name, matrix and controls, and a gradient, on a
/// stroke of a weight: `None` for one whose place isn't known.
type StrokePlaces<'a> =
    (&'a dyn Fn(&str, Option<[f64; 6]>, &[f64]) -> Option<Paint>, &'a dyn Fn(&vectorcraft_color::gradient::GradientPaint, f64) -> Option<Paint>);

/// Stroke `item` of style `st` on `object`, with its brush's settings and its pattern or gradient
/// placed. `None` when one of them isn't read.
fn styled_stroke(
    object: &Node,
    st: &crate::import::ai::style::ArtStyle,
    item: &crate::import::ai::style::StyleItem,
    paints: &StylePaints,
    (place_pattern, place_gradient): StrokePlaces,
) -> Option<AppearanceItem> {
    let crate::import::ai::style::StyleItem::Stroke { brush, pattern, profile, .. } = item else { return None };
    let own = match brush {
        Some((name, settings)) => brush_settings(object, st, name, settings, profile.is_some(), paints)?,
        None => serde_json::Map::new(),
    };
    let mut layer = stroke_layer(item, paints.arrowheads)?;
    if let AppearanceItem::Stroke(s) = &mut layer {
        s.brush_options = own;
        if let Some((name, matrix, controls)) = pattern {
            s.paint = place_pattern(name, *matrix, controls)?;
        }
        if let Paint::Gradient(g) = &s.paint {
            s.paint = place_gradient(g, s.width)?;
        }
    }
    Some(layer)
}

/// `appearance`, read from a style, with its strokes and effects at the document's scale, as the art (a
/// Large Canvas copy's is scaled up). `space`: art space to the document. `own_size`: are symbols kept
/// at their own size ([`Reader::symbols_own_size`])?
fn at_document_scale(mut appearance: Appearance, space: Affine, own_size: bool) -> Appearance {
    let k = space.determinant().abs().sqrt();
    if k.is_finite() && k > 0.0 && (k - 1.0).abs() > 1e-9 {
        appearance.scale_strokes(k);
        appearance.scale_effects(k, crate::import::data_effect_scaling(own_size));
    }
    appearance.keep_strokes_in_range();
    appearance
}

/// The style's paints if the object can take them without a drawn look.
/// Past the style limit, containers take only styles without fills or strokes.
fn unmatched_style_items<'a>(
    object: &Node,
    st: &'a crate::import::ai::style::ArtStyle,
    check_group_paints: bool,
) -> Option<&'a [crate::import::ai::style::StyleItem]> {
    if !st.plain || has_path_effects(object) {
        return None;
    }
    let style_items = match &st.one_paint {
        Some(one) => one.as_ref().ok()?,
        None => &st.items,
    };
    let on_a_path = matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    // A path has no contents but its fills and strokes.
    if st.contents_hidden && !on_a_path {
        return None;
    }
    if !style_items.is_empty() {
        if matches!(object.kind, NodeKind::SymbolInstance { .. }) {
            return None;
        }
        if object.is_container()
            && (!check_group_paints
                || (!on_a_path && slot_of(object.name.as_deref()).is_none() && (st.one_paint.is_some() || !group_paints(object, st))))
        {
            return None;
        }
    }
    Some(style_items)
}

/// Builds the appearance without a drawn look, placing patterns from the style and fitting gradients to the object.
fn unmatched_appearance(object: &Node, st: &crate::import::ai::style::ArtStyle, paints: &StylePaints) -> Option<Appearance> {
    use crate::import::ai::style::StyleItem;
    let style_items = unmatched_style_items(object, st, true)?;
    let mut items = vec![];
    for (n, item) in style_items.iter().enumerate() {
        let mut layer = match item {
            StyleItem::Fill(paint) => AppearanceItem::Fill(FillLayer::new(paint.clone())),
            StyleItem::Freeform(fill) => AppearanceItem::Fill(FillLayer::new(placed_freeform(object, fill, &[], paints)?)),
            StyleItem::Gradient { name, angle } => AppearanceItem::Fill(FillLayer::new(fitted_gradient(name.as_deref()?, *angle, paints)?)),
            StyleItem::Pattern { name, matrix, controls } => {
                AppearanceItem::Fill(FillLayer::new(unmatched_pattern(name, *matrix, controls, paints)?))
            }
            StyleItem::Stroke { .. } => unmatched_stroke(object, st, item, paints)?,
        };
        if let Some(look) = st.looks.get(n) {
            with_look(&mut layer, look);
            *layer.overprint_mut() = look.overprint;
        }
        items.push(layer);
    }
    let contents_index = if object.is_container() || matches!(object.kind, NodeKind::Text(_) | NodeKind::Image(_)) {
        st.contents_index
    } else {
        object.appearance.contents_index
    };
    Some(Appearance { items, effects: st.effects.clone(), contents_index })
}

/// The pattern `name` where a style places it, as [`unmatched_appearance`] reads it.
fn unmatched_pattern(name: &str, matrix: Option<[f64; 6]>, controls: &[f64], paints: &StylePaints) -> Option<Paint> {
    style_pattern(name, matrix, controls, paints.patterns, paints.v7_patterns, paints.names, paints.space)
}

/// Stroke `item` of style `st` on `object`, as [`unmatched_appearance`] reads it.
fn unmatched_stroke(
    object: &Node,
    st: &crate::import::ai::style::ArtStyle,
    item: &crate::import::ai::style::StyleItem,
    paints: &StylePaints,
) -> Option<AppearanceItem> {
    let crate::import::ai::style::StyleItem::Stroke { brush, pattern, profile, .. } = item else { return None };
    let mut layer = stroke_layer(item, paints.arrowheads)?;
    let AppearanceItem::Stroke(s) = &mut layer else { return None };
    if let Some((name, settings)) = brush {
        s.brush_options = brush_settings(object, st, name, settings, profile.is_some(), paints)?;
    }
    if let Some((name, matrix, controls)) = pattern {
        s.paint = unmatched_pattern(name, *matrix, controls, paints)?;
    }
    if let Paint::Gradient(g) = &s.paint {
        s.paint = fitted_gradient(g.swatch.as_deref()?, g.angle, paints)?;
    }
    Some(layer)
}

/// Is style `st` one that is read on an object like `object` ([`styled`])? `slot`: does the object stand
/// for type? `stacked`: is it a path whose several fills and strokes, Warp or effects on fills and
/// strokes are read, which no other object may read ([`crate::import::ai::style::ArtStyle::plain`])?
/// `image_shape`: is it an image with
/// effects that move its outline ([`image_shapes`])?
fn takes_style(object: &Node, st: &crate::import::ai::style::ArtStyle, slot: bool, stacked: bool, image_shape: bool) -> bool {
    let bare = st.items.is_empty();
    // A symbol instance draws its symbol's art: fills and strokes in its style paint over that art,
    // which its own fills and strokes stain instead, so it keeps its drawn look.
    let stains = matches!(object.kind, NodeKind::SymbolInstance { .. }) && !bare;
    // The caller checks a stroke with one centered width array against a look that draws.
    let unread = !slot && !st.simple && !stacked && !image_shape && !st.uneven;
    let on_members = object.is_container() && !slot && !matches!(object.kind, NodeKind::Compound { .. }) && !bare && !group_paints(object, st);
    let joins = st.pathfinder && (slot || !bare || object.is_compound_shape() || !matches!(object.kind, NodeKind::Group { clip: false, .. }));
    // The caller compares the ones that `moves_with` alone doesn't take.
    let moves = !slot && !image_shape && st.moves_outline() && !moves_as_style(object, st, true);
    let unplaced = slot && st.unplaced_gradient_stroke();
    let glows_on_strokes = st.default_inner_glow
        && (matches!(object.kind, NodeKind::SymbolInstance { .. })
            || matches!(object.kind, NodeKind::Group { .. }) && object.drawn_children().any(|c| member_has_stroke(c, 1)));
    (st.plain || stacked) && !stains && !unread && !on_members && !joins && !moves && !unplaced && !glows_on_strokes
}

/// Is the art of this object unknown until symbols or text are resolved?
fn unresolved_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) || slot_of(n.name.as_deref()).is_some()
}

/// Does `n`, a member of a group, or anything in it (to [`MAX_DEPTH`], past which it counts as yes),
/// show a stroke or have unresolved art that could show one?
fn member_has_stroke(n: &Node, depth: usize) -> bool {
    n.visible
        && n.opacity > 0.0
        && !n.is_guide()
        && (depth > MAX_DEPTH
            || unresolved_art(n)
            || n.appearance.has_drawn_stroke()
            || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.has_stroke()))
            || (!matches!(n.kind, NodeKind::Compound { .. }) && n.drawn_children().any(|c| member_has_stroke(c, depth + 1))))
}

/// Can `object`, drawn `times` as large, be drawn at the resolution of the Rasterize effect in
/// `appearance`: is the image at most 64 million pixels and [`vectorcraft_render::MAX_RASTER_SIDE`] to
/// a side? `true` without one. Unresolved art, effects under Rasterize, strokes with a brush, whose art
/// can reach past the stroke's bounds, or missing bounds keep the drawn look.
fn rasterize_fits(object: &Node, appearance: &Appearance, times: f64) -> bool {
    let Some(effect) = appearance.effects.iter().find(|e| e.visible && e.id == vectorcraft_effects::RASTERIZE) else { return true };
    fn has_item_effects(appearance: &Appearance) -> bool {
        appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible))
    }
    fn has_brush(appearance: &Appearance) -> bool {
        appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_some()))
    }
    fn unknown_reach(appearance: &Appearance) -> bool {
        has_item_effects(appearance) || has_brush(appearance)
    }
    fn unknown_bounds(n: &Node, depth: usize) -> bool {
        // A hidden member draws nothing into the image.
        if depth > 0 && !n.visible {
            return false;
        }
        depth > MAX_DEPTH
            || unresolved_art(n)
            || (depth > 0 && (n.appearance.effects.iter().any(|e| e.visible) || unknown_reach(&n.appearance)))
            || n.children().into_iter().flatten().any(|c| unknown_bounds(c, depth + 1))
    }
    if unknown_reach(appearance) || unknown_bounds(object, 0) {
        return false;
    }
    let effects = vectorcraft_effects::raster_effects(std::slice::from_ref(effect));
    let [vectorcraft_effects::RasterFx::Rasterize(raster)] = effects.as_slice() else { return false };
    let mut source = object.clone();
    source.appearance = Appearance { effects: vec![], ..appearance.clone() }.into();
    source.visual_bounds().is_some_and(|bounds| {
        let cell = raster.cell(1.0);
        let padding = 2.0 * (raster.add_around * times).min(vectorcraft_doc::rastersettings::MAX_ADD_AROUND);
        let pixels = |side| vectorcraft_effects::Rasterize::whole_pixels((side * times + padding) / cell);
        let (cols, rows) = (pixels(bounds.width()), pixels(bounds.height()));
        let side = f64::from(vectorcraft_render::MAX_RASTER_SIDE);
        // The catalog's pixel limit includes banded rendering.
        cols <= side && rows <= side && cols * rows <= 64_000_000.0
    })
}

/// Are the lengths of the shadows, glows, feathers, blurs and Rasterize that show on `appearance`'s
/// object, fills and strokes, drawn `times` as large, within the ranges the renderer draws them in
/// (`vectorcraft_effects`' raster effects)? It draws a longer one at the end of its range.
fn effect_lengths_in_range(appearance: &Appearance, times: f64) -> bool {
    const MAX_BLUR: f64 = 1000.0;
    const MAX_SHADOW_OFFSET: f64 = 1e4;
    // A length written at a Large Canvas file's size is rounded, and can be scaled this far past the end.
    const ROUNDING: f64 = 1e-6;
    let rows = appearance.items.iter().filter(|i| i.visible()).flat_map(|i| i.effects());
    appearance.effects.iter().chain(rows).filter(|e| e.visible).all(|e| {
        let within = |key: &str, max: f64| e.params[key].as_f64().is_some_and(|v| (v * times).abs() <= max * (1.0 + ROUNDING));
        match e.id.as_str() {
            vectorcraft_effects::RASTERIZE => within("addAround", vectorcraft_doc::rastersettings::MAX_ADD_AROUND),
            "stylize.dropShadow" => within("blur", MAX_BLUR) && within("x", MAX_SHADOW_OFFSET) && within("y", MAX_SHADOW_OFFSET),
            "stylize.innerGlow" | "stylize.outerGlow" => within("blur", MAX_BLUR),
            "stylize.feather" => within("radius", MAX_BLUR),
            "blur.gaussian" => within("radius", vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS),
            _ => true,
        }
    })
}

/// Is `object` a compound path with effects that reshape its paths? They came from those paths, and a style's effects would
/// replace them, so it takes no style.
fn has_path_effects(object: &Node) -> bool {
    matches!(object.kind, NodeKind::Compound { .. }) && vectorcraft_effects::has_geometry(&object.appearance.effects)
}

/// `object`'s appearance with style `st`, its drawn look `look`: `None` when the style isn't one
/// this reads, asks a symbol instance for fills or strokes or a group for some it doesn't take
/// ([`group_paints`]), has Pathfinder effects on anything but a group with no fills or strokes, moves
/// the outline of an object it isn't read on ([`moves_with`], [`image_shapes`]), or paints an object
/// other than type with a gradient of its own that an image look can't place. `outlines` is what the
/// import may still spend on comparing the object's outline with its look's.
fn styled(
    object: &Node,
    look: &Node,
    st: &crate::import::ai::style::ArtStyle,
    paints: &StylePaints,
    outlines: &mut OutlineChecks,
) -> Option<Appearance> {
    use crate::import::ai::style::StyleItem;
    // A text object's slot (an empty group standing for it) takes the style as the type will.
    let slot = slot_of(object.name.as_deref()).is_some();
    // Several fills and strokes, a Warp or an effect on a fill or stroke, on a path or a compound path.
    // The caller checks one whose Warp shows, or an effect that reshapes a fill or stroke, against its
    // drawn look ([`look_alike`]).
    let stacked = !slot && !st.simple && (st.stacked || st.path_warp) && matches!(object.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    // Warps and Transforms on an image, checked against its drawn look by the caller ([`look_alike`]).
    let image_shape = image_shapes(object, st);
    if has_path_effects(object) || !takes_style(object, st, slot, stacked, image_shape) {
        return None;
    }
    // Zig Zag shown on an object other than type. The live effect leaves a gradient where it is
    // placed, so the drawn look says where that is, unless it draws nothing: the object then keeps
    // its own.
    let zig_zag = !slot && st.effects.iter().any(|e| e.visible && e.id == "distort.zigZag");
    let none = HashSet::new();
    let copies = paints.copies.unwrap_or(&none);
    let as_look = zig_zag && draws_as_shown(look, copies);
    // A style with one gradient fill: the object's own gradient, placed as the object's fill is. (A
    // gradient on a stroke is read on type and on a path's stack, by `stroke_gradient` below.)
    let gradients = st.items.iter().filter(|i| matches!(i, StyleItem::Gradient { .. })).count();
    let own_gradient = object.appearance.fill().filter(|f| matches!(f.paint, Paint::Gradient(_)));
    // An effect that moves the outline takes the gradient along from where the object has it. The
    // drawn look has it after the move.
    if !slot && st.moves_outline() && gradients > 0 && own_gradient.is_none() {
        return None;
    }
    let rasterized = st.effects.iter().any(|e| e.visible && e.id == "blur.gaussian") || only_images(look, 0);
    // What the drawn look calls that gradient when the style doesn't name it.
    let own_name = match own_gradient.map(|f| &f.paint) {
        Some(Paint::Gradient(g)) if as_look && gradients == 1 => g.swatch.as_deref(),
        _ => None,
    };
    let placements = look_placements(look, st, paints, stacked, as_look);
    let own_places = type_gradients(look, st, paints, slot)?;
    let LookPlacements { placed, moved, .. } = &placements;
    // A stack's gradients are each its own swatch, placed where the drawn look has it: one fitted
    // to the object's bounds instead could lie elsewhere, so such a stack keeps its drawn look. So
    // are its patterns, each once, and each placed one way in the look: `placed_paints` keeps the
    // first placement of each name, and which of several is the style's isn't known (a gradient's is
    // checked with its fill, below). The same placement again (a look with a path per fill of it) is
    // still one. A gradient under Zig Zag is taken from the look the same way, and only where the look
    // places it one way: the object's own can lie elsewhere than the drawn outline has it.
    if stacked || as_look {
        let (mut seen, mut seen_patterns) = (HashSet::new(), HashSet::new());
        let placed_apart = st.items.iter().all(|i| match i {
            StyleItem::Gradient { name, .. } => name
                .as_ref()
                .map(|n| paints.names.get(Global::Gradient, n))
                .or(own_name)
                .is_some_and(|key| seen.insert(key) && placed.contains_key(key) && !(as_look && moved.contains_key(key))),
            // One within its stroke is seen through it at its place on the page, as a fill's is.
            StyleItem::Stroke { paint: Paint::Gradient(g), gradient_mode: StrokeGradientMode::Within, .. } => {
                let key = g.swatch.as_deref().map(|n| paints.names.get(Global::Gradient, n));
                key.is_some_and(|key| seen.insert(key) && placed.contains_key(key))
            }
            StyleItem::Pattern { name, .. } => {
                let key = format!("{PATTERN_KEY}{}", paints.names.get(Global::Pattern, name));
                seen_patterns.insert(key.clone()) && placed.contains_key(&key) && !moved.contains_key(&key)
            }
            _ => true,
        });
        if !placed_apart {
            return None;
        }
    }
    // A pattern placed as the drawn look has it, else as the style places it.
    let place_pattern = |name: &str, matrix: Option<[f64; 6]>, controls: &[f64]| match placed
        .get(&format!("{PATTERN_KEY}{}", paints.names.get(Global::Pattern, name)))
    {
        Some(p) => Some(p.clone()),
        None => style_pattern(name, matrix, controls, paints.patterns, paints.v7_patterns, paints.names, paints.space),
    };
    // Does a Transform draw copies of what it is on? With Transform Objects off it draws none.
    let repeats = |e: &vectorcraft_doc::Effect| {
        e.visible && e.id == "distort.transform" && e.params["objects"].as_bool() != Some(false) && e.params["copies"].as_i64().is_some_and(|c| c > 0)
    };
    let mut items = vec![];
    for (n, item) in st.items.iter().enumerate() {
        let mut layer = match item {
            StyleItem::Fill(paint) => AppearanceItem::Fill(FillLayer::new(paint.clone())),
            StyleItem::Freeform(fill) => AppearanceItem::Fill(FillLayer::new(placed_freeform(object, fill, &st.effects, paints)?)),
            StyleItem::Gradient { .. } if own_places.contains_key(&n) => AppearanceItem::Fill(FillLayer::new(own_places.get(&n)?.clone())),
            StyleItem::Gradient { name, angle } => {
                // The drawn look's gradients are keyed by the names they got in the document.
                let shown = name.as_ref().map(|n| paints.names.get(Global::Gradient, n)).or(own_name);
                let repeated = st.effects.iter().chain(st.looks.get(n).into_iter().flat_map(|l| &l.effects)).any(repeats);
                let by_look = shown.and_then(|n| placed.get(n));
                // The object's own gradient places the style's when both are of one swatch. One of
                // another swatch is used only where the drawn look is no image and doesn't place the
                // style's.
                let own_gradient = own_gradient.filter(|own| {
                    let same = matches!(&own.paint, Paint::Gradient(g) if g.swatch.is_some() && g.swatch.as_deref() == shown);
                    same || (!rasterized && by_look.is_none())
                });
                let paint = match (by_look, gradients, own_gradient) {
                    // Other objects than type: the object's own (a stack's, and one under Zig Zag,
                    // where its drawn look places it).
                    (_, 1, Some(own)) if !slot && !stacked && !as_look => own.paint.clone(),
                    // At more than one place in the look, which one is the fill's isn't known, unless
                    // an effect repeats the fill: the copies lie below the object, so the topmost.
                    (Some(p), ..) => match shown.and_then(|s| moved.get(s)) {
                        Some(top) if repeated => top.clone(),
                        Some(_) => return None,
                        None => p.clone(),
                    },
                    (None, 1, Some(own)) => own.paint.clone(),
                    // The drawn look of an object a blur (or another effect, such as Feather) turned
                    // into an image places no gradient: fitted to the object instead, the style's
                    // gradient would paint elsewhere than the file has it (its own placement isn't
                    // documented), so other objects than type keep that look.
                    _ if !slot && rasterized => return None,
                    _ => fitted_gradient(name.as_ref()?, *angle, paints)?,
                };
                AppearanceItem::Fill(FillLayer::new(paint))
            }
            StyleItem::Pattern { name, matrix, controls } => AppearanceItem::Fill(FillLayer::new(place_pattern(name, *matrix, controls)?)),
            StyleItem::Stroke { gradient_mode, .. } => {
                let shows = st.looks.get(n).is_none_or(|l| l.visible && l.opacity > 0.0);
                // A gradient stroke names its swatch (`style::stroke_item`).
                let gradient = |g: &vectorcraft_color::gradient::GradientPaint, width: f64| {
                    let as_read = || stroke_gradient(g, *gradient_mode, (shows && width > 0.0, stacked), look, &placements, paints);
                    own_places.get(&n).cloned().or_else(as_read)
                };
                styled_stroke(object, st, item, paints, (&place_pattern, &gradient))?
            }
        };
        if let Some(look) = st.looks.get(n) {
            with_look(&mut layer, look);
        }
        items.push(layer);
    }
    let contents_index = if object.is_container() || matches!(object.kind, NodeKind::Text(_) | NodeKind::Image(_)) {
        st.contents_index
    } else {
        object.appearance.contents_index
    };
    let mut appearance = Appearance { items, effects: st.effects.clone(), contents_index };
    if let Some(at) = effect_on_art(object, &appearance, look, paints)
        && let Some(params) = appearance.effects.get_mut(at).and_then(|e| e.params.as_object_mut())
    {
        params.insert("onArt".into(), true.into());
    }
    // On objects other than type, Zig Zag, whose ridges are placed by VectorCraft's own rule, and
    // Pucker & Bloat are kept only where they draw the outlines the drawn look has. A hidden one
    // draws nothing, so there is nothing to compare. With Zig Zag alone, what the look doesn't draw
    // isn't compared, and a path's or compound path's look that draws nothing is compared by its
    // hidden objects only: it needn't show the object. The look of a brushed stroke has the outlines
    // of the brush's pieces: the caller compares it.
    let brushed = appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()));
    let puckers = puckers_outline(&st.effects);
    if zig_zag || (!slot && puckers) {
        let whole = puckers || matches!(object.kind, NodeKind::Group { .. });
        if whole && !reshapes_whole(object, &appearance) {
            return None;
        }
        // The strokes' and effects' lengths at the scale of the object and its look (a Large Canvas
        // copy's is up).
        let k = paints.space.determinant().abs().sqrt();
        let mut drawn = appearance.clone();
        if k.is_finite() && k > 0.0 && (k - 1.0).abs() > 1e-9 {
            drawn.scale_strokes(k);
            drawn.scale_effects(k, vectorcraft_effects::scale_effect);
        }
        let compared = |look: &Node, n: &Node| puckers || if as_look { paints.drawn_in(look, n) } else { !paints.copied(n) };
        let alike =
            |look: &Node, outlines: &mut OutlineChecks| draws_look_outline(object, &drawn, look, &|n| compared(look, n), whole || as_look, outlines);
        if !brushed && !alike(look, outlines) && !with_last_ridges(object, &drawn, look, outlines).is_some_and(|ridged| alike(&ridged, outlines)) {
            return None;
        }
    }
    heads_placed(object, look, appearance, paints.space, outlines)
}

/// Drawn look `look` of path `object`, whose only shown geometry effect in `appearance` is Zig Zag,
/// with the last ridge of its closed outlines where Zig Zag puts it: files can draw that one ridge
/// almost flat, between the points beside it. `None` without such a ridge, for another object or
/// effect, and for more points than [`MAX_OUTLINE_LINES`] or than `checks` has left, which the points
/// are taken from.
fn with_last_ridges(object: &Node, appearance: &Appearance, look: &Node, checks: &mut OutlineChecks) -> Option<Node> {
    /// Move the last points of the paths in `n` drawn as `live` that lie near the line between the
    /// points beside them, as do the handles there, a quarter of the ridge's height at most, onto
    /// `live`'s. Were there any?
    fn ridged(n: &mut Node, live: &PathData, depth: usize) -> bool {
        use kurbo::ParamCurveNearest;
        // How far the last point lies from that line, and the furthest that it or a handle does.
        let height = |anchors: &craft_geom::Anchors| {
            let (last, before, first) = (anchors.last()?, anchors.get(anchors.len().checked_sub(2)?)?, anchors.first()?);
            let line = kurbo::Line::new(before.p, first.p);
            let off = |p: kurbo::Point| line.nearest(p, 1e-6).distance_sq.sqrt();
            Some((off(last.p), [last.p, last.h_in, last.h_out, before.h_out, first.h_in].map(off).into_iter().fold(0.0, f64::max)))
        };
        let mut found = false;
        if let NodeKind::Path { path, .. } = &mut n.kind
            && path.subpaths.len() == live.subpaths.len()
        {
            for (drawn, live) in path.subpaths.iter_mut().zip(&live.subpaths) {
                let same = drawn.closed && live.closed && drawn.anchors.len() == live.anchors.len();
                let flat = same && height(&drawn.anchors).zip(height(&live.anchors)).is_some_and(|((_, own), (ridge, _))| own < ridge / 4.0);
                if let (true, Some(to), Some(last)) = (flat, live.anchors.last(), drawn.anchors.last_mut()) {
                    *last = *to;
                    found = true;
                }
            }
        }
        if depth < MAX_DEPTH {
            for c in n.children_mut().into_iter().flatten() {
                found |= ridged(Arc::make_mut(c), live, depth + 1);
            }
        }
        found
    }
    let NodeKind::Path { path, .. } = &object.kind else { return None };
    let mut shown = appearance.effects.iter().filter(|e| e.visible && vectorcraft_effects::is_geometry(&e.id));
    let zig_zag = shown.next().filter(|e| e.id == "distort.zigZag")?;
    let ridges = zig_zag.params["ridges"].as_f64().filter(|r| *r >= 1.0)?;
    let points = path_size(object).0 as f64 * (ridges + 1.0);
    if shown.next().is_some() || checks.left.pairs == 0 || points > MAX_OUTLINE_LINES.min(checks.left.lines) as f64 {
        return None;
    }
    checks.left.lines = checks.left.lines.saturating_sub(points as usize);
    let live = vectorcraft_effects::apply_geometry(std::slice::from_ref(zig_zag), path, path.bounds()?);
    let mut look = look.clone();
    ridged(&mut look, &live, 0).then_some(look)
}

/// Which effect of `appearance`, read for the path or compound path `object`, works on what the
/// object's fills and strokes draw (`onArt`) and not on its path: its one shown Outline Stroke,
/// Scribble or Convert to Shape, where drawn look `look` has the paints that gives. Another visible
/// geometry effect, a row with its own effects, a stroke that is not a plain line, or a look without
/// paths leaves the mode off.
///
/// - Outline Stroke: the look has no strokes. That of fills alone also has the path's own bounds.
/// - Scribble: the look has filled hatching over a stroked object, or only strokes as wide as the
///   scribble's lines. A matching width distinguishes the stroked look when the object has a fill
///   or none of its original strokes match that width.
/// - Convert to Shape: the object has a stroke. The look has only strokes or only fills, matching
///   the object's topmost paint, and a stroke-only object's look has a different box from the one
///   the path's own bounds give.
fn effect_on_art(object: &Node, appearance: &Appearance, look: &Node, paints: &StylePaints) -> Option<usize> {
    if !matches!(object.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }) {
        return None;
    }
    let drawn: Vec<&AppearanceItem> = appearance.items.iter().filter(|i| vectorcraft_effects::paints(i) && i.opacity() > 0.0).collect();
    let has_stroke = drawn.iter().any(|i| !i.is_fill());
    if drawn.is_empty() || drawn.iter().any(|i| !i.effects().is_empty()) {
        return None;
    }
    // A look can have the outline of a stroke that isn't plain as a fill, whatever the effect works on.
    // Dashes along the path are plain: the look strokes them unless the effect outlined them.
    if drawn.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if !crate::ai_ops::plain_stroke(s))) {
        return None;
    }
    let mut on = appearance.effects.iter().enumerate().filter(|(_, e)| e.visible && vectorcraft_effects::is_geometry(&e.id));
    let (Some((at, e)), None) = (on.next(), on.next()) else { return None };
    if !vectorcraft_effects::takes_on_art(&e.id) {
        return None;
    }
    let mut shown = LookPaints::default();
    shown.add(look, look, paints);
    if !shown.fills && shown.widths.is_empty() {
        return None;
    }
    let params = vectorcraft_effects::merged_params(&e.id, &e.params);
    // The look and the object are at the scale of the page, and the style's lengths are not.
    let k = paints.space.determinant().abs().sqrt();
    let has_fill = drawn.iter().any(|i| i.is_fill());
    let near = |a: f64, b: f64| (a - b).abs() <= 0.05 * k;
    let on_art = match e.id.as_str() {
        "path.outlineStroke" if has_stroke => shown.widths.is_empty(),
        // On the path, the effect outlines a line of 1 pt along it, which reaches past it.
        "path.outlineStroke" => {
            let (look, own) = (shown.bounds?, object.geometric_bounds()?);
            shown.widths.is_empty() && near(look.x0, own.x0) && near(look.y0, own.y0) && near(look.x1, own.x1) && near(look.y1, own.y1)
        }
        "stylize.scribble" => {
            let line = params["strokeWidth"].as_f64()?;
            let as_wide = |w: f64| (w - line).abs() <= 0.01 * line;
            // A stroke as wide as the lines tells nothing apart on an object without a fill.
            let told = has_fill || !drawn.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if as_wide(s.width)));
            if shown.widths.is_empty() { has_stroke } else { told && !shown.fills && shown.widths.iter().all(|w| as_wide(w / k)) }
        }
        _ if !has_stroke => false,
        _ => {
            let one_kind = if drawn.last()?.is_fill() { shown.widths.is_empty() } else { !shown.fills };
            one_kind && (has_fill || !is_box_of(shown.bounds?, object.geometric_bounds()?, &params, k))
        }
    };
    on_art.then_some(at)
}

/// Is `shape` the box that a Convert to Shape effect with `params` gives a path with bounds `path`,
/// both at `k` times the scale of `params`? A relative size that takes off more than the path has
/// gives a side of 0, as the effect draws it.
fn is_box_of(shape: Rect, path: Rect, params: &serde_json::Value, k: f64) -> bool {
    let length = |key: &str| params[key].as_f64().unwrap_or(0.0) * k;
    let (w, h) = if params["relative"].as_bool() == Some(false) {
        (length("width"), length("height"))
    } else {
        // A size taken below zero is zero, as `vectorcraft_effects::stylize::convert_to_shape` draws it.
        ((path.width() + length("extraW")).max(0.0), (path.height() + length("extraH")).max(0.0))
    };
    let (a, b) = (shape.center(), path.center());
    let near = |a: f64, b: f64| (a - b).abs() <= 0.05 * k;
    near(shape.width(), w) && near(shape.height(), h) && near(a.x, b.x) && near(a.y, b.y)
}

/// What the paths and compound paths of a drawn look paint with.
#[derive(Default)]
struct LookPaints {
    /// One of them paints a fill.
    fills: bool,
    /// The widths of the strokes they paint.
    widths: Vec<f64>,
    /// The bounds of the ones that paint.
    bounds: Option<Rect>,
}

impl LookPaints {
    /// Adds what `n`, in drawn look `look`, draws. Nothing at 0% opacity in the look draws; the look's
    /// own opacity is the object's.
    fn add(&mut self, n: &Node, look: &Node, paints: &StylePaints) {
        if !paints.drawn_in(look, n) || (n.id != look.id && n.opacity <= 0.0) {
            return;
        }
        match &n.kind {
            NodeKind::Path { clipping: false, .. } | NodeKind::Compound { .. } => {
                let mut painted = false;
                for item in n.appearance.items.iter().filter(|i| vectorcraft_effects::paints(i) && i.opacity() > 0.0) {
                    painted = true;
                    match item {
                        AppearanceItem::Fill(_) => self.fills = true,
                        AppearanceItem::Stroke(s) => self.widths.push(s.width),
                    }
                }
                if painted && let Some(b) = n.geometric_bounds() {
                    self.bounds = Some(self.bounds.map_or(b, |all| all.union(b)));
                }
            }
            NodeKind::Group { children, .. } => children.iter().for_each(|c| self.add(c, look, paints)),
            _ => {}
        }
    }
}

/// Is one of `effects` a shown Pucker & Bloat that moves the outline, read only on the objects
/// [`reshapes_whole`] names?
pub fn puckers_outline(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id == "distort.puckerBloat" && random_transform::number(&e.params, "amount") != Some(0.0))
}

/// Does everything `object` paints with `appearance` move with its outline under Zig Zag or Pucker &
/// Bloat: is it a path, a compound path or a group without a clip or opacity mask
/// ([`outlines_only`]) whose members all do ([`reshapes_alike`]), and does `appearance` paint with
/// no gradient or pattern (which stay where they are placed)?
pub fn reshapes_whole(object: &Node, appearance: &Appearance) -> bool {
    let group = matches!(object.kind, NodeKind::Group { .. });
    outlines_only(object)
        && object.children().into_iter().flatten().all(|c| if group { reshapes_alike(c, 1) } else { moves_alike(c, 1) })
        && !appearance.items.iter().any(|i| matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. }))
}

/// Does everything that `n`, a member of a group that Zig Zag or Pucker & Bloat reshapes, paints
/// move with its outline: is it an object [`moves_alike`] takes, except that it and the members of
/// its groups may have effects that only reshape their outlines ([`reshapes`])? VectorCraft draws a
/// member's own effects before the group's.
fn reshapes_alike(n: &Node, depth: usize) -> bool {
    let group = matches!(n.kind, NodeKind::Group { .. });
    depth <= MAX_DEPTH
        && outlines_only(n)
        && n.appearance.effects.iter().all(reshapes)
        && n.appearance.items.iter().all(|i| i.effects().is_empty() && !matches!(i.paint(), Paint::Gradient(_) | Paint::Pattern { .. }))
        && n.children().into_iter().flatten().all(|c| if group { reshapes_alike(c, depth + 1) } else { moves_alike(c, depth + 1) })
}

/// Is `e` an effect that draws nothing but its object's outline reshaped: Zig Zag, Pucker & Bloat,
/// Twist or Free Distort?
fn reshapes(e: &Effect) -> bool {
    matches!(e.id.as_str(), "distort.zigZag" | "distort.puckerBloat" | "distort.twist" | "distort.freeDistort")
}

/// What `appearance` paints on path or compound path `object`: its fills' outline and its strokes'
/// areas, heads included, measured exactly (a node's visual bounds allow a head its whole reach on
/// every side). `None` for another object or an appearance that paints nothing.
fn painted_bounds(object: &Node, appearance: &Appearance) -> Option<Rect> {
    let (path, rule) = whole_path(object)?;
    path_painted_bounds(&path, rule, appearance)
}

/// [`painted_bounds`] for the outline `path`, filled by `rule`.
fn path_painted_bounds(path: &PathData, rule: FillRule, appearance: &Appearance) -> Option<Rect> {
    let mut out = None;
    for item in &appearance.items {
        let painted = match item {
            AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() => path.drawn_bounds(false),
            AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => {
                vectorcraft_effects::stroke::outline_region_untrimmed(path, rule, s).bounds()
            }
            _ => None,
        };
        out = craft_geom::union_opt(out, painted);
    }
    out
}

/// Does an effect other than Transform that shows in `appearance` reshape its object or a fill or stroke
/// of it?
fn reshaped(appearance: &Appearance) -> bool {
    let reshapes = |e: &Effect| e.visible && e.id != "distort.transform" && vectorcraft_effects::is_geometry(&e.id);
    appearance.effects.iter().any(reshapes) || appearance.items.iter().any(|i| i.visible() && vectorcraft_effects::has_geometry(i.effects()))
}

/// How Transform `e`, when it shows, moves its object and how many copies it makes, or `None` where it
/// does more than move it. Whether patterns move along makes no difference to where the object is.
fn moves_only(e: &Effect) -> Option<(Vec2, usize)> {
    let mut effect = e.clone();
    if let Some(p) = effect.params.as_object_mut() {
        p.insert("patterns".into(), false.into());
    }
    vectorcraft_effects::transform_translation(&effect)
}

/// What an object that paints `bounds` draws with the Transforms of `appearance` that only move it: the
/// bounds moved, or for copies the box from the original to the last copy (each copy is moved once more
/// than the one before, so the others lie between them). Its other effects leave the bounds as they are.
/// So do all of them where it has copies and an effect other than Transform reshapes it or a fill or
/// stroke of it: the arrowheads on its copies are then not compared one by one with its drawn look
/// ([`crate::import::ai::envelope::copied_alike`]).
fn moved_bounds(bounds: Rect, appearance: &Appearance) -> Rect {
    if reshaped(appearance) && crate::import::ai::envelope::copies(appearance) > 0 {
        return bounds;
    }
    appearance.effects.iter().fold(bounds, |bounds, e| match moves_only(e) {
        Some((step, 0)) => bounds + step,
        Some((step, copies)) => bounds.union(bounds + step * copies as f64),
        None => bounds,
    })
}

/// The places of `object` and its copies, with what its strokes scale by at each
/// ([`vectorcraft_effects::transform_places`]), where a Transform of `appearance` scales, rotates or
/// reflects the copies. An empty list uses [`moved_bounds`] for moves or reshaped objects.
/// `None` if placement fails, or if finding the places and painting every copy for both placements of
/// the arrowheads takes more than [`MAX_OUTLINE_LINES`] or than `checks` has left.
fn turned_places(object: &Node, appearance: &Appearance, checks: &mut OutlineChecks) -> Option<Vec<(Affine, f64)>> {
    use crate::import::ai::envelope::{copies, painted_work};
    let places = copies(appearance).saturating_add(1);
    let turns = |e: &Effect| e.visible && e.id == "distort.transform" && moves_only(e).is_none();
    if places == 1 || !appearance.effects.iter().any(turns) || reshaped(appearance) {
        return Some(Vec::new());
    }
    let (path, _) = whole_path(object)?;
    // Each effect measures the outline at every place, and each copy is made once more below.
    let measured = path.anchor_count().saturating_add(1).saturating_mul(appearance.effects.len().saturating_add(1));
    let mut left = MAX_OUTLINE_LINES.min(checks.left.lines);
    let mut spend = |work: usize| {
        left = left.checked_sub(work)?;
        checks.left.lines -= work;
        Some(())
    };
    spend(measured.saturating_mul(places))?;
    let mut live = object.clone();
    live.appearance = appearance.clone().into();
    let places = vectorcraft_effects::transform_places(&live, places)?;
    // A longer copy has more dashes along it.
    for (map, by) in &places {
        let mut scaled = appearance.clone();
        scaled.scale_strokes(*by);
        let work = painted_work(&Node::path(object.id, path.transformed(*map), Appearance::default()), &scaled);
        spend(work.saturating_mul(2))?;
    }
    Some(places)
}

/// What path or compound path `object` paints with `appearance` at all of `places` ([`turned_places`]).
fn placed_bounds(object: &Node, appearance: &Appearance, places: &[(Affine, f64)]) -> Option<Rect> {
    let (path, rule) = whole_path(object)?;
    places.iter().fold(None, |all, (map, by)| {
        let mut scaled = appearance.clone();
        scaled.scale_strokes(*by);
        craft_geom::union_opt(all, path_painted_bounds(&path.transformed(*map), rule, &scaled))
    })
}

/// Does the fill or stroke `item` show: it is neither hidden nor at 0% opacity?
fn is_shown(item: &AppearanceItem) -> bool {
    item.visible() && item.opacity() > 0.0
}

/// The drawn look `n` without the objects, fills and strokes that don't show. A clipping path stays. Of an object at
/// 0% opacity in a group with paint of its own, the shape stays, which that paint follows ([`bare_shape`]).
fn shown_art(n: &Node) -> Node {
    shown_member(n, MemberPaint::default())
}

/// What the groups around an object paint along it.
#[derive(Clone, Copy, Default)]
struct MemberPaint {
    /// A fill, a stroke or an effect of one draws.
    any: bool,
    /// One of them draws along a shape without area too.
    along_lines: bool,
}

/// [`shown_art`] of `n`, in groups that paint `around` it.
fn shown_member(n: &Node, around: MemberPaint) -> Node {
    let mut n = n.clone();
    if !n.appearance.items.iter().all(is_shown) {
        n.appearance.items.retain(is_shown);
    }
    let own = &n.appearance;
    let along_lines = own.has_drawn_stroke() || own.items.iter().any(AppearanceItem::paints_without_input);
    let around = MemberPaint { any: around.any || own.paints_members(), along_lines: around.along_lines || along_lines };
    if let NodeKind::Group { children, clip } = &mut n.kind {
        let clipping = if *clip { vectorcraft_doc::clipping_path_in(children) } else { None };
        let shown = |(i, c): (usize, &Arc<Node>)| {
            let clips = clipping == Some(i);
            if clips && matches!(c.kind, NodeKind::Group { .. }) {
                // The objects of a group that clips shape what shows also at 0% opacity.
                Some(c.clone())
            } else if clips || (c.visible && c.opacity > 0.0) {
                Some(Arc::new(shown_member(c, around)))
            } else if around.any {
                bare_shape(c, around.along_lines).map(Arc::new)
            } else {
                None
            }
        };
        *children = children.iter().enumerate().filter_map(shown).collect();
    }
    n
}

/// Can a fill paint object `n`: is it a path or compound path with a subpath whose points don't lie on one line, or
/// another object?
fn has_area(n: &Node) -> bool {
    let Some((path, _)) = whole_path(n) else { return true };
    path.subpaths.iter().any(|sp| {
        let Some(start) = sp.anchors.first().map(|a| a.p) else { return false };
        let points = || sp.anchors.iter().flat_map(|a| [a.h_in, a.p, a.h_out]).map(move |p| p - start);
        let far = points().fold(Vec2::ZERO, |far, v| if v.hypot2() > far.hypot2() { v } else { far });
        points().any(|v| far.cross(v).abs() > 1e-6 * far.hypot())
    })
}

/// What the paint of a group follows of its member `n` when `n` itself doesn't show: `n` without its own fills and
/// strokes and those of its members. `None` for an object that such paint doesn't cover: a hidden one, a guide, an
/// image, a symbol instance and, unless the paint draws `along_lines`, a path without area.
fn bare_shape(n: &Node, along_lines: bool) -> Option<Node> {
    let covered = !matches!(n.kind, NodeKind::Image(_) | NodeKind::SymbolInstance { .. }) && !n.extras().operand_instance;
    if !n.visible || n.is_guide() || !covered || !(along_lines || has_area(n)) {
        return None;
    }
    let mut n = n.clone();
    n.appearance.items.clear();
    match &mut n.kind {
        NodeKind::Group { children, clip: false } => {
            *children = children.iter().filter_map(|c| bare_shape(c, along_lines).map(Arc::new)).collect();
        }
        NodeKind::Text(t) => {
            for run in &mut t.runs {
                (run.style.fill, run.style.stroke) = (Paint::None, Paint::None);
            }
        }
        _ => {
            for c in n.children_mut().into_iter().flatten() {
                Arc::make_mut(c).appearance.items.clear();
            }
        }
    }
    Some(n)
}

/// `appearance` (on `object`, whose drawn look is `look`, in a space `space` takes to the
/// document) with its strokes' arrowheads placed as the look draws them: the tips on the ends of
/// the path, or past them by the line's length under each head (Extend), whichever gives the
/// object, moved and copied as its Transform effects say ([`moved_bounds`], [`turned_places`]), the
/// look's bounds within a quarter of the least distance a head moves between the two (at least
/// 0.05 pt, at most 0.5 pt). `None` when neither does (the file draws the heads elsewhere: on other
/// subpaths, say), or when both do and any head, those of the copies included, moves 0.2 pt or more
/// between them (the bounds can't tell which the file draws). Fills and strokes that don't show count
/// for nothing. Measuring turned copies is taken from what `checks` has left.
fn heads_placed(object: &Node, look: &Node, mut appearance: Appearance, space: Affine, checks: &mut OutlineChecks) -> Option<Appearance> {
    let k = space.determinant().abs().sqrt();
    let k = if k.is_finite() && k > 0.0 { k } else { 1.0 };
    // How far each head moves between the placements (its line's length under it): the least and
    // the most.
    let (mut shift, mut most) = (f64::INFINITY, 0.0f64);
    for item in appearance.items.iter().filter(|i| is_shown(i)) {
        let AppearanceItem::Stroke(s) = item else { continue };
        for (head, end) in [(&s.start_arrow, false), (&s.end_arrow, true)] {
            if let Some(Arrowhead::Custom(c)) = head {
                let moves = c.stop() * s.arrow_weight(end) * k;
                (shift, most) = (shift.min(moves), most.max(moves));
            }
        }
    }
    if shift.is_infinite() {
        return Some(appearance);
    }
    let want = shown_art(look).visual_bounds()?;
    // Well under the distance between the placements, and under half a point: a look without
    // those heads, or with them elsewhere, is off by more.
    let tolerance = (shift / 4.0).clamp(0.05, 0.5);
    let mut fits = vec![];
    let at_scale = |appearance: &Appearance| {
        let mut scaled = appearance.clone();
        scaled.items.retain(is_shown);
        scaled.scale_strokes(k);
        scaled.scale_effects(k, vectorcraft_effects::scale_effect);
        scaled
    };
    let places = turned_places(object, &at_scale(&appearance), checks)?;
    // A copy's heads move as much more as its strokes are wider.
    let most = most * places.iter().map(|(_, by)| *by).fold(1.0, f64::max);
    for align in [ArrowAlign::Tip, ArrowAlign::Extend] {
        for item in &mut appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                s.arrow_align = align;
            }
        }
        let scaled = at_scale(&appearance);
        let got = if places.is_empty() { moved_bounds(painted_bounds(object, &scaled)?, &scaled) } else { placed_bounds(object, &scaled, &places)? };
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].iter().fold(0.0f64, |m, d| m.max(d.abs()));
        if off <= tolerance {
            fits.push(align);
        }
    }
    // Both fit when the bounds can't tell the placements apart (the end inside the bounds of the
    // line's other segments), unless every head moves so little that either draws alike.
    let align = match fits.as_slice() {
        [one] => *one,
        [first, _] if most < 0.2 => *first,
        _ => return None,
    };
    for item in &mut appearance.items {
        if let AppearanceItem::Stroke(s) = item {
            s.arrow_align = align;
        }
    }
    Some(appearance)
}

/// How far, in points, an outline drawn with a reshaping effect may lie from its drawn look's
/// ([`draws_look_outline`]): the look's coordinates are written to a few decimals.
const OUTLINE_TOLERANCE: f64 = 0.25;

/// How far, in points, a flattened outline in [`draws_look_outline`] may lie from its curves.
const OUTLINE_FLATNESS: f64 = OUTLINE_TOLERANCE / 10.0;

/// How far apart, in points, [`draws_look_outline`] checks points along each flattened segment.
const OUTLINE_SPACING: f64 = OUTLINE_TOLERANCE / 2.0;

/// How close, in points, each checked point must lie to the other flattened outline: every point
/// between two checked ones is within half the spacing of one, and both outlines are within the
/// flatness of their curves, so the curves are then within [`OUTLINE_TOLERANCE`] of each other.
const OUTLINE_POINT_LIMIT: f64 = OUTLINE_TOLERANCE - 2.0 * OUTLINE_FLATNESS - OUTLINE_SPACING / 2.0;

/// Most point-to-segment distances worked out for one object, over all its look's outlines.
const MAX_OUTLINE_PAIRS: usize = 4_000_000;

/// Most flattened segments [`draws_look_outline`] makes for one object, over its own outlines (a
/// group's members' included) and all its look's, and most work that placing the arrowheads on one
/// object's turned copies takes ([`turned_places`]).
pub const MAX_OUTLINE_LINES: usize = 100_000;

/// Can the outlines of `object` keep within [`MAX_OUTLINE_LINES`]? Each path segment flattens to one
/// line or more, so an object with more of them keeps its drawn look here, and so does one with groups
/// nested too deeply. A save asks before it runs the object's effects.
pub fn outlines_countable(object: &Node) -> bool {
    /// Take `n`, the objects in it and their paths' segments from `left`: `false` once that runs
    /// out, or for groups nested too deeply.
    fn counted(n: &Node, left: &mut usize, depth: usize) -> bool {
        let size = n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.segment_count()).sum()).saturating_add(1);
        let Some(rest) = left.checked_sub(size) else { return false };
        *left = rest;
        depth < MAX_DEPTH && n.children().into_iter().flatten().all(|c| counted(c, left, depth + 1))
    }
    let mut size_left = MAX_OUTLINE_LINES;
    counted(object, &mut size_left, 0)
}

/// Can the segments that the effects of `object` make, those that a later Convert to Shape replaces
/// included, keep within [`MAX_OUTLINE_LINES`], as [`draws_look_outline`] counts them before the
/// effects run? A member with geometry effects of its own counts as one object, as its art, which is
/// what the count there takes, isn't at hand in a save.
pub fn effects_countable(object: &Node) -> bool {
    /// Take `n`, the objects in it and what `makes` makes of their paths' segments from `left`: `false`
    /// once that runs out, or for groups nested too deeply.
    fn counted(n: &Node, makes: Makes, left: &mut usize, depth: usize) -> bool {
        let (segments, _) = path_size(n);
        // The segments are measured only where they fit as they are.
        if segments >= *left {
            return false;
        }
        let made = n.path_data().map_or(0, |p| makes.segments(p, segments).max(segments).saturating_add(makes.lost(p, segments)));
        let Some(rest) = left.checked_sub(made.saturating_add(1)) else { return false };
        *left = rest;
        depth < MAX_DEPTH
            && n.children().into_iter().flatten().all(|c| {
                if Makes::of(&c.appearance.effects).0.kept {
                    return counted(c, makes, left, depth + 1);
                }
                left.checked_sub(1).inspect(|rest| *left = *rest).is_some()
            })
    }
    counted(object, Makes::of(&object.appearance.effects).0, &mut { MAX_OUTLINE_LINES }, 0)
}

/// Most segments and objects counted and flattened segments made for all the objects of one import,
/// definitions included ([`OutlineWork::lines`]): 16 objects' worth. An object that needs more than
/// are left keeps its drawn look.
const MAX_FILE_OUTLINE_LINES: usize = 16 * MAX_OUTLINE_LINES;

/// Most point-to-segment distances worked out for all the objects of one import, definitions
/// included: 16 objects' worth. An object that needs more than are left keeps its drawn look.
const MAX_FILE_OUTLINE_PAIRS: usize = 16 * MAX_OUTLINE_PAIRS;

/// What an import may still spend on comparing outlines with drawn looks ([`draws_look_outline`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct OutlineWork {
    /// Segments and objects counted, before effects run on them, flattened segments made, and the work
    /// of [`turned_places`].
    pub(super) lines: usize,
    /// Point-to-segment distances worked out.
    pub(super) pairs: usize,
}

/// The outline comparisons of one import: what they may still spend, and what the objects they
/// accepted draw.
pub(super) struct OutlineChecks {
    pub(super) left: OutlineWork,
    /// How many times as large as it is read the document can draw the art: a Large Canvas file's
    /// scale in a definition, which is read at the file's size, and on the layers when the reader
    /// doesn't apply it ([`Reader::large_canvas`]); 1 on layers read at the document's size.
    /// Outlines are compared at that size.
    pub(super) scale: f64,
    /// The art that accepted objects draw, their effects applied, by id: a group around such an
    /// object is checked with it, and doesn't work it out again ([`Self::object_done`]).
    drawn: HashMap<NodeId, Node>,
}

/// Comparisons that may spend nothing.
impl Default for OutlineChecks {
    fn default() -> Self {
        Self { left: OutlineWork::default(), scale: 1.0, drawn: HashMap::new() }
    }
}

impl OutlineChecks {
    /// The comparisons of a new import, with all they may spend.
    pub(super) fn new() -> Self {
        Self { left: OutlineWork { lines: MAX_FILE_OUTLINE_LINES, pairs: MAX_FILE_OUTLINE_PAIRS }, ..Self::default() }
    }

    /// An object with an art style has been read, on `%_` lines when `hidden`. What it draws is
    /// kept only then: no other object has a styled object around it to be checked with it.
    fn object_done(&mut self, hidden: bool) {
        if !hidden {
            self.drawn.clear();
        }
    }
}

/// Most pieces that Twist or Free Distort splits a segment into.
const MAX_SPLIT: usize = 64;

/// At most how many segments effects make of a path.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Makes {
    /// Twist or Free Distort comes first and splits the path itself, into this many pieces for each
    /// length of its box's diagonal.
    split: Option<f64>,
    /// How many segments each segment becomes, each piece of a split one with `split`.
    times: usize,
    /// How many segments there are whatever the path has, after a Convert to Shape.
    shape: Option<usize>,
    /// What the effects before the first Convert to Shape make of the path, which that shape
    /// replaces: `split` and `times` of theirs. `None` without such effects.
    replaced: Option<(Option<f64>, usize)>,
    /// How many segments each later Convert to Shape replaces, over them all.
    reshaped: usize,
    /// A Convert to Shape replaces what an effect whose result isn't counted made.
    uncounted: bool,
    /// No effect changes the path.
    kept: bool,
}

impl Makes {
    /// No effects.
    const NONE: Self = Self { split: None, times: 1, shape: None, replaced: None, reshaped: 0, uncounted: false, kept: true };

    /// The shown effects of `effects`, and whether they are all counted: one whose result isn't
    /// bounded by the segments it is given counts as leaving their number.
    fn of(effects: &[Effect]) -> (Self, bool) {
        effects.iter().filter(|e| e.visible).fold((Self::NONE, true), |(made, known), e| {
            let count = |key: &str, default: f64, max: f64| random_transform::num(&e.params, key, default).clamp(0.0, max) as usize;
            let times = |times| Self { times, kept: false, ..Self::NONE };
            let next = match e.id.as_str() {
                "distort.zigZag" => times(count("ridges", 4.0, 100.0) + 1),
                "distort.transform" => times(count("copies", 0.0, 1e6) + 1),
                "stylize.roundCorners" => times(2),
                // Pieces a sixteenth of the diagonal long, shorter past half a turn.
                "distort.twist" => {
                    let turn = random_transform::num(&e.params, "angle", 0.0).to_radians().abs();
                    Self { split: Some((2.0 + 4.0 * turn).max(16.0)), ..times(1) }
                }
                "distort.freeDistort" => Self { split: Some(16.0), ..times(1) },
                // A shape has at most eight segments, whatever path it stands for.
                "convertToShape.rectangle" | "convertToShape.roundedRectangle" | "convertToShape.ellipse" => {
                    Self { shape: Some(8), uncounted: !known, ..times(1) }
                }
                "distort.puckerBloat" | "distort.tweak" | "path.outlineObject" => times(1),
                id if vectorcraft_effects::is_geometry(id) || vectorcraft_effects::is_pathfinder(id) => return (made.then(times(1)), false),
                _ => return (made, known),
            };
            (made.then(next), known)
        })
    }

    /// These effects, and `next` on what they draw.
    fn then(self, next: Self) -> Self {
        if self.kept {
            return next;
        }
        // How long the segments are by then isn't known.
        let more = |split: Option<f64>, times: usize| times.saturating_mul(if split.is_some() { MAX_SPLIT } else { 1 });
        if next.shape.is_none() {
            let times = more(next.split, next.times);
            return Self { times: self.times.saturating_mul(times), shape: self.shape.map(|n| n.saturating_mul(times)), ..self };
        }
        // The shape in `next` replaces what these effects make, and what `next`'s before it make of
        // that.
        let times = next.replaced.map_or(1, |(split, times)| more(split, times));
        let (replaced, reshaped) = match self.shape {
            Some(n) => (self.replaced, n.saturating_mul(times)),
            None => (Some((self.split, self.times.saturating_mul(times))), 0),
        };
        Self {
            replaced,
            reshaped: self.reshaped.saturating_add(reshaped).saturating_add(next.reshaped),
            uncounted: self.uncounted || next.uncounted,
            ..next
        }
    }

    /// Do they start from the lengths of the path's segments?
    fn measures(self) -> bool {
        (self.split.is_some() && self.shape.is_none()) || matches!(self.replaced, Some((Some(_), _)))
    }

    /// At most how many segments they make of `path`, which has `segments`.
    fn segments(self, path: &PathData, segments: usize) -> usize {
        self.shape.unwrap_or_else(|| Self::made(path, segments, self.split, self.times))
    }

    /// At most how many segments they make of `path`, which has `segments`, that a Convert to Shape
    /// then replaces.
    fn lost(self, path: &PathData, segments: usize) -> usize {
        self.replaced.map_or(0, |(split, times)| Self::made(path, segments, split, times)).saturating_add(self.reshaped)
    }

    /// `times` segments of each segment of `path`, which has `segments`, or of each piece `split`
    /// makes of them.
    fn made(path: &PathData, segments: usize, split: Option<f64>, times: usize) -> usize {
        split.map_or(segments, |split| pieces(path, split)).saturating_mul(times)
    }
}

/// How many pieces Twist or Free Distort splits the segments of `path` into, at `split` pieces for
/// each length of its box's diagonal (a group's box, which is no smaller, makes no more).
fn pieces(path: &PathData, split: f64) -> usize {
    let diagonal = path.bounds().map_or(0.0, |b| b.width().hypot(b.height()));
    let piece = (diagonal / split).max(1e-3);
    let segment = |s: &craft_geom::SubPath, i: usize| {
        let c = s.segment(i);
        let length = c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
        ((length / piece).ceil() as usize).clamp(1, MAX_SPLIT)
    };
    path.subpaths.iter().map(|s| (0..s.segment_count()).map(|i| segment(s, i)).sum::<usize>().max(1)).sum()
}

/// Does VectorCraft draw member `n` with its own effects before those of the group around it? A
/// hidden member and a guide keep their plain outlines, which the group's bounds may still take in.
fn drawn_reshaped(n: &Node) -> bool {
    n.visible && !matches!(n.kind, NodeKind::Path { guide: true, .. })
}

/// The segments of `n`'s own path, a subpath without any (a lone anchor) as one, and how many
/// subpaths it has.
fn path_size(n: &Node) -> (usize, usize) {
    n.path_data().map_or((0, 0), |p| (p.subpaths.iter().map(|s| s.segment_count().max(1)).sum(), p.subpaths.len()))
}

/// The outline of path `n`, or of compound path `n` from its members that are `compared`; `None` for
/// any other object.
fn leaf_outline(n: &Node, compared: &dyn Fn(&Node) -> bool) -> Option<PathData> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.clone()),
        NodeKind::Compound { children, .. } => {
            let members = children.iter().filter(|c| compared(c)).filter_map(|c| c.path_data());
            Some(PathData::new(members.flat_map(|p| p.subpaths.iter().cloned()).collect()))
        }
        _ => None,
    }
}

/// What a shown fill or stroke that paints draws on its outline.
#[derive(Debug)]
struct Painted {
    /// The color as it displays. `None` where what is painted isn't compared: a gradient or a
    /// pattern, a stroke with more to it than [`Mark::Stroke`] says, or art with an effect or an
    /// opacity mask that isn't on its outline.
    color: Option<[f32; 3]>,
    /// With that of the object and the groups around it that draw nothing else ([`Outlines::end`]).
    opacity: f32,
    /// Its own, or that of such an object or group.
    blend: BlendMode,
    mark: Mark,
    /// The innermost object or group around it that draws its contents as one: a [`Fence`], by its
    /// place in [`Outlines::fences`].
    fence: Option<usize>,
}

/// Where a [`Painted`] paints.
#[derive(Debug)]
enum Mark {
    Fill(FillRule),
    /// A centered stroke of one width. The miter limit is 0 without mitered corners, and the dash
    /// pattern with its offset last is empty for a solid line.
    Stroke {
        width: f64,
        cap: LineCap,
        join: LineJoin,
        miter: f64,
        dash: Vec<f64>,
    },
}

impl Painted {
    /// Do `self` and `other`, on the same outline, look the same: each color channel within 1/50,
    /// the opacity within 1/100 and the measures of a stroke within 1/100 of a point or of
    /// themselves? What is around them is left out ([`same_fences`]).
    fn alike(&self, other: &Self) -> bool {
        let close = |a: f64, b: f64| (a - b).abs() <= 0.01 * a.abs().max(b.abs()).max(1.0);
        let marks = match (&self.mark, &other.mark) {
            (Mark::Fill(a), Mark::Fill(b)) => a == b,
            (Mark::Stroke { width, cap, join, miter, dash }, Mark::Stroke { width: w, cap: c, join: j, miter: m, dash: d }) => {
                (cap, join) == (c, j)
                    && close(*width, *w)
                    && close(*miter, *m)
                    && dash.len() == d.len()
                    && dash.iter().zip(d).all(|(a, b)| close(*a, *b))
            }
            _ => false,
        };
        let (Some(a), Some(b)) = (self.color, other.color) else { return false };
        marks && a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.02) && (self.opacity - other.opacity).abs() <= 0.01 && self.blend == other.blend
    }

    /// Does painting it once more on the same outline draw nothing new?
    fn covers(&self) -> bool {
        self.opacity >= 1.0 && self.blend == BlendMode::Normal
    }
}

/// An object or group that draws what is in it as one before it goes on what is below it, so that
/// it looks unlike the same art without it ([`Outlines::end`]).
struct Fence {
    opacity: f32,
    blend: BlendMode,
    /// Is it isolated, with art in it that blends with what is below that art?
    isolate: bool,
    /// Does the art in it knock out what is below that art in it, where that changes anything?
    knocks: bool,
    /// Does its opacity scale what it knocks out of the knockout group around it?
    shape: bool,
    /// The next one around it.
    around: Option<usize>,
}

impl Fence {
    /// Do `self` and `other` draw the same contents the same, the opacity within 1/100?
    fn alike(&self, other: &Self) -> bool {
        (self.opacity - other.opacity).abs() <= 0.01
            && (self.blend, self.isolate, self.knocks, self.shape) == (other.blend, other.isolate, other.knocks, other.shape)
    }
}

/// A fill or stroke, or a [`Fence`] with what is in it: one step of what an object draws.
#[derive(Clone, Copy)]
struct Element {
    at: At,
    /// Does it blend with what is below it in a mode other than Normal?
    blends: bool,
    /// Does it cover what is below it ([`Painted::covers`])?
    solid: bool,
}

/// Where in [`Outlines`] an [`Element`] is.
#[derive(Clone, Copy)]
enum At {
    /// The outline, and the fill or stroke on it.
    Paint(usize, usize),
    Fence(usize),
}

/// What the groups around an object mean for its paint. The whole group's opacity, blend mode and
/// isolation are left out: an object's are written on its look too.
#[derive(Clone, Copy)]
struct Around {
    /// Has none of them an opacity mask or an effect that doesn't only reshape outlines?
    plain: bool,
    /// Do objects knock out what is below them in the innermost one?
    knocks: bool,
}

impl Around {
    /// Inside a whole group with Knockout Group set to `knockout`. Where that is `Neutral`, it is left
    /// to what is around the group, which isn't read yet: that counts as no knockout.
    fn whole(knockout: Knockout) -> Self {
        Self { plain: true, knocks: knockout.resolve(false) }
    }

    /// `self` and `n` in it, around what is in `n`.
    fn and(self, n: &Node) -> Self {
        let plain = self.plain && n.extras().mask.is_none() && n.appearance.effects.iter().all(|e| !e.visible || reshapes(e));
        Self { plain, knocks: n.knockout.resolve(self.knocks) }
    }

    /// What `a` paints in it on an outline filled by `rule`, bottom first.
    fn paints(self, a: &Appearance, rule: FillRule) -> Vec<Painted> {
        let shown = a.items.iter().filter(|i| i.visible() && !i.paint().is_none());
        let painted = shown.map(|item| {
            let (mark, plain) = match item {
                AppearanceItem::Fill(_) => (Mark::Fill(rule), true),
                AppearanceItem::Stroke(s) => {
                    let dash = s.dash.as_ref().filter(|d| d.is_dashed());
                    let miter = if s.join == LineJoin::Miter { s.miter_limit } else { 0.0 };
                    let lengths = dash.map_or(vec![], |d| d.pattern.iter().copied().chain([d.offset]).collect());
                    let plain = s.align == vectorcraft_doc::StrokeAlign::Center
                        && s.start_arrow.is_none()
                        && s.end_arrow.is_none()
                        && s.profile.is_none()
                        && s.brush.is_none()
                        && dash.is_none_or(|d| !d.align_corners);
                    (Mark::Stroke { width: s.width, cap: s.cap, join: s.join, miter, dash: lengths }, plain)
                }
            };
            let color = match item.paint() {
                Paint::Solid { color, .. } if plain && self.plain && item.effects().is_empty() => Some(color.to_rgb()),
                _ => None,
            };
            Painted { color, opacity: item.opacity(), blend: item.blend(), mark, fence: None }
        });
        painted.collect()
    }
}

/// The outlines an object draws, bottom first, each with what paints it, and how the objects and
/// groups they are in draw them together.
#[derive(Default)]
struct Outlines {
    paths: Vec<(PathData, Vec<Painted>)>,
    fences: Vec<Fence>,
    /// What isn't in a fence yet, bottom first.
    open: Vec<Element>,
}

impl Outlines {
    /// The outline of a path or compound path, above the others. Lone anchors draw nothing.
    fn push(&mut self, path: PathData, by: Vec<Painted>) {
        let n = self.paths.len();
        let element = |(i, p): (usize, &Painted)| Element { at: At::Paint(n, i), blends: p.blend != BlendMode::Normal, solid: p.covers() };
        if path.subpaths.iter().any(|s| s.segment_count() > 0) {
            self.open.extend(by.iter().enumerate().map(element));
        }
        self.paths.push((path, by));
    }

    /// Everything that `n`, in `around`, draws has been added, after the first `from` of
    /// [`Self::open`]. Where `n` draws its contents like the same art without `n`, no fence is added:
    /// its opacity and blend mode go to the only thing in it, or it has neither. Otherwise `n` is a
    /// [`Fence`]. It is one too where they are the same only as nothing in it overlaps.
    fn end(&mut self, n: &Node, from: usize, around: Around) {
        let inside = self.open.get(from..).unwrap_or_default();
        let Some(&first) = inside.first() else { return };
        if n.passes_knockout_through() {
            return;
        }
        let one = inside.len() == 1;
        let (blends, solid) = (inside.iter().any(|e| e.blends), inside.iter().all(|e| e.solid));
        let normal = n.blend == BlendMode::Normal;
        let isolate = n.isolate && blends;
        // A path's fills and strokes don't knock each other out. Neither one thing alone nor art that
        // covers what is below it looks different for it.
        let knocks = n.knocks_out(around.knocks) && !one && !solid;
        let shape = n.knockout_shape && n.opacity < 1.0 && around.knocks;
        // Among objects that knock each other out, the things in `n` do so together, and one alone
        // that isn't opaque knocks out less in `n`: there only the opacity of the object itself is
        // left out of what it knocks out.
        let apart = around.knocks && !solid;
        let alike = !apart && if one { !blends || (normal && !isolate) } else { normal && n.opacity >= 1.0 && !isolate && !knocks };
        if !alike || shape {
            let fence = Some(self.fences.len());
            for e in self.open.drain(from..) {
                match e.at {
                    At::Paint(path, i) => {
                        if let Some(p) = self.paths.get_mut(path).and_then(|(_, by)| by.get_mut(i)) {
                            p.fence = fence;
                        }
                    }
                    At::Fence(f) => {
                        if let Some(f) = self.fences.get_mut(f) {
                            f.around = fence;
                        }
                    }
                }
            }
            self.open.push(Element { at: At::Fence(self.fences.len()), blends: !normal || (blends && !isolate), solid: false });
            self.fences.push(Fence { opacity: n.opacity, blend: n.blend, isolate, knocks, shape, around: None });
        } else if one {
            let (opacity, blend) = match first.at {
                At::Paint(path, i) => {
                    let Some(p) = self.paths.get_mut(path).and_then(|(_, by)| by.get_mut(i)) else { return };
                    (&mut p.opacity, &mut p.blend)
                }
                At::Fence(f) => {
                    let Some(f) = self.fences.get_mut(f) else { return };
                    (&mut f.opacity, &mut f.blend)
                }
            };
            *opacity *= n.opacity;
            if !normal {
                *blend = n.blend;
            }
            if let Some(e) = self.open.last_mut() {
                e.blends |= !normal;
                e.solid &= normal && n.opacity >= 1.0;
            }
        }
    }
}

/// Are fences `a` of `ours` and `b` of `theirs`, with all those around them, alike one by one
/// ([`Fence::alike`])? `pairs` holds which of `theirs` each of `ours` stands for, and the other way
/// round, from the calls before: each stands for one.
fn same_fences(
    (mut a, ours): (Option<usize>, &[Fence]),
    (mut b, theirs): (Option<usize>, &[Fence]),
    pairs: &mut (Vec<Option<usize>>, Vec<Option<usize>>),
) -> bool {
    loop {
        let (x, y) = match (a, b) {
            (None, None) => return true,
            (Some(x), Some(y)) => (x, y),
            _ => return false,
        };
        let (Some(o), Some(t)) = (ours.get(x), theirs.get(y)) else { return false };
        let (Some(for_o), Some(for_t)) = (pairs.0.get_mut(x), pairs.1.get_mut(y)) else { return false };
        match (*for_o, *for_t) {
            (None, None) if o.alike(t) => (*for_o, *for_t) = (Some(y), Some(x)),
            // Those around them were paired with them.
            (Some(paired), _) => return paired == y,
            _ => return false,
        }
        (a, b) = (o.around, t.around);
    }
}

/// Do `ours` and `theirs`, each fill and stroke bottom first with the index of its outline, draw the
/// same one after another, in fences alike (`ours_in` and `theirs_in`)? `same` holds, for each outline
/// of `theirs`, those of `ours` that it matches, in order. A fill or stroke that draws the one before
/// it once more counts with that one where it draws nothing new ([`Painted::covers`]).
fn paints_alike(
    (ours, ours_in): (&[(usize, &Painted)], &[Fence]),
    (theirs, theirs_in): (&[(usize, &Painted)], &[Fence]),
    same: &[Vec<usize>],
) -> bool {
    let mut pairs = (vec![None; ours_in.len()], vec![None; theirs_in.len()]);
    let mut alike = |i: usize, j: usize| {
        let (Some((o, a)), Some((t, b))) = (ours.get(i), theirs.get(j)) else { return false };
        a.alike(b) && same.get(*t).is_some_and(|on| on.binary_search(o).is_ok()) && same_fences((a.fence, ours_in), (b.fence, theirs_in), &mut pairs)
    };
    let (mut i, mut j) = (0, 0);
    while alike(i, j) {
        let (first, covers) = ((i, j), ours.get(i).is_some_and(|(_, p)| p.covers()));
        (i, j) = (i + 1, j + 1);
        while covers && alike(i, first.1) {
            i += 1;
        }
        while covers && alike(first.0, j) {
            j += 1;
        }
    }
    (i, j) == (ours.len(), theirs.len())
}

/// `n` with the objects in it that `drawn` has the art of as that art, taken from `drawn`, where
/// they draw it ([`drawn_reshaped`]), with the transparency they have.
fn with_drawn(n: &Node, drawn: &mut HashMap<NodeId, Node>, depth: usize) -> Node {
    let mut n = n.clone();
    if drawn.is_empty() || depth >= MAX_DEPTH || !matches!(n.kind, NodeKind::Group { .. }) {
        return n;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| drawn_reshaped(c)) {
        if let Some(mut art) = drawn.remove(&c.id) {
            // The art was worked out before the object's transparency was read.
            (art.opacity, art.blend, art.isolate, art.knockout, art.knockout_shape) = (c.opacity, c.blend, c.isolate, c.knockout, c.knockout_shape);
            *c = Arc::new(art);
        } else if matches!(c.kind, NodeKind::Group { .. }) {
            *c = Arc::new(with_drawn(c, drawn, depth + 1));
        }
    }
    n
}

/// The outlines `object` draws with `appearance`'s effects, each with what paints it, which its
/// drawn look must show: a path's or compound path's own, or those of a
/// group's shown members, reshaped with the whole group. With them, that art as an object without
/// effects. Members in `drawn` are taken from it as they draw. `whole` is the Knockout Group that a
/// group's look has for it. `None` for any other object.
fn live_outlines(object: &Node, appearance: &Appearance, whole: Knockout, drawn: &mut HashMap<NodeId, Node>) -> Option<(Outlines, Node)> {
    fn members(n: &Node, around: Around, out: &mut Outlines, depth: usize) -> bool {
        if !n.visible || n.is_guide() {
            return true;
        }
        let (inside, from) = (around.and(n), out.open.len());
        if let Some(path) = leaf_outline(n, &|_| true) {
            out.push(path, inside.paints(&n.appearance, path_rule(n)));
        } else if !matches!(n.kind, NodeKind::Group { clip: false, .. })
            || depth >= MAX_DEPTH
            || !n.children().into_iter().flatten().all(|c| members(c, inside, out, depth + 1))
        {
            return false;
        }
        out.end(n, from, around);
        true
    }
    /// The outlines of the shown members of `n`, bottom first, each with its fill rule.
    fn leaves(n: &Node, out: &mut Vec<(PathData, FillRule)>, depth: usize) {
        if !n.visible || n.is_guide() || depth > MAX_DEPTH {
            return;
        }
        if let Some(path) = leaf_outline(n, &|_| true) {
            out.push((path, path_rule(n)));
        } else {
            n.children().into_iter().flatten().for_each(|c| leaves(c, out, depth + 1));
        }
    }
    let plain = Appearance { effects: vec![], ..appearance.clone() };
    let (around, mut out) = (Around::whole(whole), Outlines::default());
    // The object is itself on `%_` lines, as copies in its look are: all of it is compared.
    if let Some(path) = leaf_outline(object, &|_| true) {
        // Its effects work from its own bounds.
        let bounds = path.bounds().unwrap_or_default();
        let path = vectorcraft_effects::apply_geometry(&appearance.effects, &path, bounds);
        let kind = NodeKind::Path { path: path.clone(), rule: path_rule(object), live: None, clipping: false, guide: object.is_guide() };
        let mut art = Node::new(object.id, kind);
        art.appearance = plain.into();
        out.push(path, around.paints(appearance, path_rule(object)));
        return Some((out, art));
    }
    let mut live = with_drawn(object, drawn, 0);
    live.appearance = Appearance { effects: appearance.effects.clone(), ..Appearance::default() }.into();
    let mut art = vectorcraft_effects::evaluate_container(None, &live)?;
    // The group's own fills and strokes, left out of that art, paint each member's outline, below or
    // above them all.
    let mut own = vec![];
    if !plain.items.is_empty() {
        art.children().into_iter().flatten().for_each(|c| leaves(c, &mut own, 1));
    }
    let paint = |items: &[AppearanceItem], out: &mut Outlines| {
        for item in items {
            let item = Appearance { items: vec![item.clone()], ..Appearance::default() };
            for (path, rule) in &own {
                out.push(path.clone(), around.paints(&item, *rule));
            }
        }
    };
    let (below, above) = plain.items.split_at(plain.contents_index.unwrap_or(0).min(plain.items.len()));
    paint(below, &mut out);
    if !art.children().into_iter().flatten().all(|c| members(c, around, &mut out, 1)) {
        return None;
    }
    paint(above, &mut out);
    art.appearance = plain.into();
    Some((out, art))
}

/// Does path, compound path or group `object` with `appearance`'s effects draw every outline of its
/// drawn look `look`, as `look` draws its own (each within [`OUTLINE_TOLERANCE`] of the other), and
/// does `look` show and paint every outline that `object` paints, and no others (a hidden `object`'s
/// look is hidden with it, and need only paint them)? The objects of the look that aren't `compared`
/// are left out, with all they hold, and the look needn't show what `object` paints unless it
/// `shows`. A group's look also has to paint them alike and in the same order, in objects and groups
/// that draw them together alike ([`paints_alike`]): its members have paint of their own, where a
/// path's comes from its style. An outline that both fill by the Non-Zero rule has to run the same
/// way everywhere in both, or everywhere the other way: a loop run the other way alone can make a
/// hole or fill one. `false` for anything else: a look holding other than paths or a path with a
/// reshaping effect of its own, outlines too detailed to compare, and paths that one has in a
/// compound path and the other as separate ones (a compound path's fill has holes where its paths
/// overlap, by its fill rule, and separate paths cover each other). The outlines are compared at the
/// size the document draws them ([`OutlineChecks::scale`]). The work is taken from what `checks` has
/// left before it is done, and `false` once that runs out. `checks` keeps what an accepted object
/// draws, for a group around it.
fn draws_look_outline(
    object: &Node,
    appearance: &Appearance,
    look: &Node,
    compared: &dyn Fn(&Node) -> bool,
    shows: bool,
    checks: &mut OutlineChecks,
) -> bool {
    /// A line of a flattened outline, and the direction the outline runs there ([`directed`]).
    type Directed = (kurbo::Line, kurbo::Vec2);
    /// An outline of the object, flattened.
    struct Live {
        lines: Vec<Directed>,
        bounds: kurbo::Rect,
        /// Does a fill by the Non-Zero rule paint it?
        wound: bool,
        /// Must the look show it, as the object paints it, and does it?
        needed: bool,
        shown: bool,
    }
    /// The outlines of look `n` that are `compared`, each with what paints it: nothing with `visible`
    /// where it or a group around it is hidden (`around` is `None`). Each object's segments (an
    /// object without any, or that isn't compared, counts as one) are taken from `left` before they
    /// are copied: `false` once that runs out, and where an object draws its paths reshaped by
    /// effects of its own.
    fn leaves(
        n: &Node,
        compared: &dyn Fn(&Node) -> bool,
        visible: bool,
        around: Option<Around>,
        out: &mut Outlines,
        left: &mut usize,
        depth: usize,
    ) -> bool {
        if !compared(n) {
            let looked_at = *left > 0;
            *left = left.saturating_sub(1);
            return looked_at;
        }
        let inside = around.filter(|_| n.visible || !visible).map(|a| if depth == 0 { a } else { a.and(n) });
        let from = out.open.len();
        let members: usize = match &n.kind {
            NodeKind::Compound { children, .. } => children.iter().map(|c| path_size(c).0.max(1)).sum(),
            _ => path_size(n).0,
        };
        let Some(rest) = left.checked_sub(members.max(1)) else {
            *left = left.saturating_sub(1);
            return false;
        };
        *left = rest;
        if vectorcraft_effects::has_geometry(&n.appearance.effects) {
            return false;
        }
        if let Some(path) = leaf_outline(n, compared) {
            out.push(path, inside.map_or(vec![], |a| a.paints(&n.appearance, path_rule(n))));
        } else if !matches!(n.kind, NodeKind::Group { clip: false, .. })
            || depth >= MAX_DEPTH
            || !n.children().into_iter().flatten().all(|c| leaves(c, compared, visible, inside, out, left, depth + 1))
        {
            return false;
        }
        // The look's own transparency is the object's.
        if let Some(around) = around.filter(|_| depth > 0) {
            out.end(n, from, around);
        }
        true
    }
    /// Does one of `by` fill by the Non-Zero rule?
    fn wound(by: &[Painted]) -> bool {
        by.iter().any(|p| matches!(p.mark, Mark::Fill(FillRule::NonZero)))
    }
    /// The segments of `path`, drawn `scale` times as large, flattened, taken from the `left` that
    /// the object's outlines and its look's share: `None` without any, or with more than are left
    /// or than [`MAX_OUTLINE_PAIRS`] lets two outlines have. Flattening stops at the curve that
    /// passes that number, and what it made until then is taken too.
    fn segments(path: &PathData, scale: f64, left: &mut usize) -> Option<Vec<kurbo::Line>> {
        use kurbo::PathEl;
        let max = MAX_OUTLINE_PAIRS.isqrt().min(*left);
        let mut out: Vec<kurbo::Line> = vec![];
        let (mut start, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
        for el in path.to_bezpath() {
            let el = kurbo::Affine::scale(scale) * el;
            let from = last;
            // `flatten` gives a curve as lines, and a line as itself.
            craft_geom::flatten([PathEl::MoveTo(from), el], OUTLINE_FLATNESS, |el| {
                let to = match el {
                    PathEl::LineTo(q) => q,
                    PathEl::ClosePath => start,
                    _ => return,
                };
                if out.len() <= max {
                    #[cfg(test)]
                    OUTLINE_LINES.set(OUTLINE_LINES.get() + 1);
                    out.push(kurbo::Line::new(last, to));
                }
                last = to;
            });
            if let PathEl::MoveTo(q) = el {
                (start, last) = (q, q);
            }
            if out.len() > max {
                *left = left.saturating_sub(out.len());
                return None;
            }
        }
        *left -= out.len();
        (!out.is_empty()).then_some(out)
    }
    /// `lines`, each with the direction its outline runs there: its own where it is longer than
    /// [`OUTLINE_TOLERANCE`], and otherwise that of the shortest run of such lines from one end to
    /// the other that gets that far. It is zero in a run that doesn't: that can go any way on
    /// outlines that close.
    fn directed(lines: Vec<kurbo::Line>) -> Vec<Directed> {
        let mut out: Vec<Directed> = Vec::with_capacity(lines.len());
        // Where the run begins: the index of its first line, and that line's start.
        let mut run: Option<(usize, kurbo::Point)> = None;
        for l in lines {
            let own = l.p1 - l.p0;
            // Another subpath begins, or a line that needs no run.
            if own.hypot() > OUTLINE_TOLERANCE || out.last().is_some_and(|(before, _)| before.p1 != l.p0) {
                run = None;
            }
            if own.hypot() > OUTLINE_TOLERANCE {
                out.push((l, own));
                continue;
            }
            let (first, start) = *run.get_or_insert((out.len(), l.p0));
            out.push((l, kurbo::Vec2::ZERO));
            let chord = l.p1 - start;
            if chord.hypot() > OUTLINE_TOLERANCE {
                out.iter_mut().skip(first).for_each(|(_, way)| *way = chord);
                run = None;
            }
        }
        out
    }
    /// Does every point of segments `a` lie close enough to segments `b` ([`OUTLINE_POINT_LIMIT`])?
    /// Each segment is checked at both ends (the last point of an open outline starts no segment)
    /// and at points at most [`OUTLINE_SPACING`] apart between them (two outlines can share their
    /// vertices and join them differently). Each distance worked out from a point to a segment of
    /// `b` (a projection onto it) is taken from `budget`: `false` once that runs out. A point is
    /// tried first against the segment the point before it was close to, as neighbors mostly share
    /// it. With `way` 1, a segment of `b` whose direction ([`directed`]) is more than 120° from that
    /// of one of `a` doesn't count for it, and with -1, one that is so far from the opposite one.
    fn near(a: &[Directed], b: &[Directed], way: Option<f64>, budget: &mut usize) -> bool {
        use kurbo::{ParamCurve, ParamCurveArclen, ParamCurveNearest};
        let mut at = 0;
        let runs = |u: kurbo::Vec2, v: kurbo::Vec2| way.is_none_or(|way| way * u.dot(v) >= -0.5 * u.hypot() * v.hypot());
        let mut close = |along: kurbo::Vec2, p: kurbo::Point| {
            for i in (at..b.len()).chain(0..at) {
                let (Some(left), Some((t, runs_along))) = (budget.checked_sub(1), b.get(i)) else { return false };
                *budget = left;
                #[cfg(test)]
                OUTLINE_PAIRS.set(OUTLINE_PAIRS.get() + 1);
                if t.nearest(p, 1e-6).distance_sq <= OUTLINE_POINT_LIMIT * OUTLINE_POINT_LIMIT && runs(along, *runs_along) {
                    at = i;
                    return true;
                }
            }
            false
        };
        for (s, along) in a {
            let steps = (s.arclen(1e-6) / OUTLINE_SPACING).ceil();
            let steps = if steps.is_finite() && steps >= 1.0 { steps as usize } else { 1 };
            if !(0..=steps).all(|k| close(*along, s.eval(k as f64 / steps as f64))) {
                return false;
            }
        }
        true
    }
    /// The box round segments `lines` (`None` without any).
    fn bounds(lines: &[kurbo::Line]) -> Option<kurbo::Rect> {
        let first = lines.first()?.p0;
        Some(lines.iter().fold(kurbo::Rect::from_points(first, first), |r, l| r.union_pt(l.p0).union_pt(l.p1)))
    }
    /// Does the look with outlines `theirs` draw each of them as one of the object's, `ours`, that
    /// the object paints too where the look paints it, and, when it `shows`, show every one of `ours`
    /// that it must, both drawn `scale` times as large, with the segments and distances taken from
    /// `left`? With `paints`, does it paint them alike too ([`paints_alike`])?
    fn same_outlines(ours: &Outlines, theirs: &Outlines, shows: bool, paints: bool, scale: f64, left: &mut OutlineWork) -> bool {
        let mut live = vec![];
        let mut painted = vec![];
        // Lone anchors draw no outline.
        for (path, by) in ours.paths.iter().filter(|(p, _)| p.subpaths.iter().any(|s| s.segment_count() > 0)) {
            let Some(lines) = segments(path, scale, &mut left.lines) else { return false };
            let Some(bounds) = bounds(&lines) else { return false };
            painted.extend(by.iter().map(|p| (live.len(), p)));
            live.push(Live { lines: directed(lines), bounds, wound: wound(by), needed: !by.is_empty(), shown: false });
        }
        if live.is_empty() {
            return false;
        }
        // Two outlines each within the tolerance of the other have boxes as close: the boxes are
        // compared first, then the points, all from one budget for the object.
        let boxed =
            |a: kurbo::Rect, b: kurbo::Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= OUTLINE_TOLERANCE);
        // Each of the look's outlines (a fill and a stroke draw the same one) is one of the object's:
        // one the object paints where the look draws it, so that no art of the look is lost.
        let mut same = vec![];
        for (t, by) in &theirs.paths {
            let draws = !by.is_empty();
            let Some(t) = segments(t, scale, &mut left.lines) else { return false };
            let Some(r) = bounds(&t) else { return false };
            let t = directed(t);
            let ways: &[Option<f64>] = if wound(by) { &[Some(1.0), Some(-1.0)] } else { &[None] };
            let (mut drawn, mut on) = (false, vec![]);
            for (i, o) in live.iter_mut().enumerate() {
                let Some(rest) = left.pairs.checked_sub(1) else { return false };
                left.pairs = rest;
                let ways: &[Option<f64>] = if o.wound { ways } else { &[None] };
                let mut near = |way| near(&t, &o.lines, way, &mut left.pairs) && near(&o.lines, &t, way, &mut left.pairs);
                if boxed(r, o.bounds) && ways.iter().any(|way| near(*way)) {
                    o.shown |= draws;
                    drawn |= o.needed || !draws;
                    on.push(i);
                }
            }
            if !drawn {
                return false;
            }
            same.push(on);
        }
        if shows && !live.iter().all(|o| o.shown || !o.needed) {
            return false;
        }
        let shown: Vec<_> = theirs.paths.iter().enumerate().flat_map(|(t, (_, by))| by.iter().map(move |p| (t, p))).collect();
        !paints || paints_alike((&painted, &ours.fences), (&shown, &theirs.fences), &same)
    }
    /// Counts an object before its effects run.
    struct Count<'a> {
        /// The art of the objects a check accepted before.
        drawn: &'a HashMap<NodeId, Node>,
        /// How much more it may hold.
        left: usize,
        /// The objects and subpaths looked at, and the segments measured.
        seen: usize,
        /// The segments taken that a Convert to Shape replaces ([`Makes::lost`]).
        lost: usize,
    }
    impl Count<'_> {
        /// Take `n`, the objects in it and the segments of their paths, or those that `effects`,
        /// their own effects and then `outer` make of them where that is more, from what is left,
        /// with those the effects make on the way that a Convert to Shape replaces: `false` once that
        /// runs out, for a member with an effect that isn't counted ([`Makes::of`]), or for groups
        /// nested too deeply. An object in `drawn` (`art` when this is in one) counts as its art
        /// does, where it draws that ([`drawn_reshaped`]).
        fn take(&mut self, n: &Node, effects: &[Effect], outer: Makes, art: bool, depth: usize) -> bool {
            let (segments, subpaths) = path_size(n);
            self.seen = self.seen.saturating_add(subpaths).saturating_add(1);
            let (own, known) = Makes::of(effects);
            if (!known && depth > 0) || segments >= self.left {
                return false;
            }
            let makes = own.then(outer);
            if makes.measures() {
                self.seen = self.seen.saturating_add(segments);
            }
            let made = n.path_data().map_or(0, |p| makes.segments(p, segments)).max(segments);
            let lost = n.path_data().map_or(0, |p| makes.lost(p, segments));
            let Some(rest) = self.left.checked_sub(made.saturating_add(lost).saturating_add(1)) else { return false };
            self.left = rest;
            self.lost += lost;
            let saved = self.drawn;
            depth < MAX_DEPTH
                && n.children().into_iter().flatten().all(|c| match saved.get(&c.id) {
                    Some(drawn) if !art && drawn_reshaped(c) => self.take(drawn, &[], makes, true, depth + 1),
                    _ => self.take(c, &c.appearance.effects, makes, art, depth + 1),
                })
        }
    }
    // Each path segment flattens to one line or more, so an object with more of them than lines
    // allowed is given up before its effects run, having spent what looking at it took. What its
    // effects may make is taken before they run (all that one object may, with an effect whose
    // result isn't counted), and what they made in its place once they have, except for what they
    // made that a Convert to Shape replaced: that stays taken.
    let (scale, work) = (checks.scale, &mut checks.left);
    let most = MAX_OUTLINE_LINES.min(work.lines);
    let (makes, known) = Makes::of(&appearance.effects);
    let mut count = Count { drawn: &checks.drawn, left: most, seen: 0, lost: 0 };
    let counted = count.take(object, &appearance.effects, Makes::NONE, false, 0);
    if !counted {
        work.lines = work.lines.saturating_sub(count.seen);
        return false;
    }
    let (taken, lost) = (most - count.left, count.lost);
    work.lines -= taken;
    let mut theirs = Outlines::default();
    let most = MAX_OUTLINE_LINES.min(work.lines);
    let mut left = most;
    let read = leaves(look, compared, object.visible, Some(Around::whole(look.knockout)), &mut theirs, &mut left, 0);
    work.lines -= most - left;
    if !read {
        return false;
    }
    if !known {
        let Some(rest) = work.lines.checked_sub(MAX_OUTLINE_LINES) else { return false };
        work.lines = rest;
    }
    let Some((ours, art)) = live_outlines(object, appearance, look.knockout, &mut checks.drawn) else { return false };
    let work = &mut checks.left;
    let mut made = Count { drawn: &HashMap::new(), left: usize::MAX, seen: 0, lost: 0 };
    if made.take(&art, &[], Makes::NONE, true, 0) {
        let back = if known {
            taken - lost
        } else if makes.uncounted {
            0
        } else {
            MAX_OUTLINE_LINES
        };
        work.lines = (work.lines + back).saturating_sub(usize::MAX - made.left);
    }
    let most = OutlineWork { lines: MAX_OUTLINE_LINES.min(work.lines), pairs: MAX_OUTLINE_PAIRS.min(work.pairs) };
    let mut left = most;
    let group = matches!(object.kind, NodeKind::Group { .. });
    let alike = same_outlines(&ours, &theirs, shows, group, scale, &mut left);
    work.lines -= most.lines - left.lines;
    work.pairs -= most.pairs - left.pairs;
    if alike && appearance.effects.iter().all(reshapes) {
        checks.drawn.insert(object.id, art);
    }
    alike
}

/// The settings of its own that a stroke has with a brush of the file, by their `brush.options` names.
type BrushOptions = serde_json::Map<String, serde_json::Value>;

/// The strokes with a brush of the listed art styles, by the style's name ([`Reader::style_brushes`]).
pub(super) type StyleBrushes = HashMap<String, OwnBrushes>;

/// For each fill and stroke of an art style, the settings of its own that a stroke whose brush is read
/// has; `None` for a stroke whose brush isn't read, and for the others.
#[derive(Default)]
pub(super) struct OwnBrushes {
    /// For the style's own ones.
    pub whole: Vec<Option<BrushOptions>>,
    /// For those of [`crate::import::ai::style::ArtStyle::partial`].
    pub part: Vec<Option<BrushOptions>>,
}

/// Resolves a pattern paint from its name, matrix and controls.
pub(super) type StylePatternPaint<'a> = dyn FnMut(&str, Option<[f64; 6]>, &[f64]) -> Option<Paint> + 'a;

/// What the fills and strokes of a graphic style are made with, on no object.
pub(super) struct StyleParts<'a> {
    /// The file's gradients by name.
    pub gradients: &'a HashMap<String, Gradient>,
    /// The file's symbols read as arrowheads, by name.
    pub arrowheads: &'a HashMap<String, Option<Arc<CustomArrowhead>>>,
    /// The paint of a pattern by its name, matrix and controls ([`style_pattern`]).
    pub pattern: &'a mut StylePatternPaint<'a>,
    /// The brushes of the style's strokes ([`OwnBrushes`]).
    pub brushes: &'a [Option<BrushOptions>],
}

impl StyleParts<'_> {
    /// The settings of its own that the brush of stroke `n` has, when that brush is read.
    fn brush(&self, n: usize) -> Option<&BrushOptions> {
        self.brushes.get(n)?.as_ref()
    }

    /// Fill or stroke `item`, number `n` of its style: `None` when it names a gradient, pattern, brush
    /// or arrowhead that isn't among these.
    fn layer(&mut self, n: usize, item: &crate::import::ai::style::StyleItem) -> Option<AppearanceItem> {
        use crate::import::ai::style::StyleItem;
        let mut layer = match item {
            StyleItem::Fill(paint) => AppearanceItem::Fill(FillLayer::new(paint.clone())),
            StyleItem::Stroke { pattern, brush, .. } => {
                let mut layer = stroke_layer(item, self.arrowheads)?;
                if let AppearanceItem::Stroke(s) = &mut layer {
                    if brush.is_some() {
                        s.brush_options.clone_from(self.brush(n)?);
                    }
                    if let Some((name, matrix, controls)) = pattern {
                        s.paint = (self.pattern)(name, *matrix, controls)?;
                    }
                }
                layer
            }
            // Its points are fractions of an object's box, and a graphic style has no object.
            StyleItem::Freeform(_) => return None,
            StyleItem::Gradient { name, angle } => AppearanceItem::Fill(FillLayer::new(named_gradient(name.as_deref()?, *angle, self.gradients)?)),
            StyleItem::Pattern { name, matrix, controls } => AppearanceItem::Fill(FillLayer::new((self.pattern)(name, *matrix, controls)?)),
        };
        // A gradient stroke names its swatch (`style::stroke_item`, `style::OnePaint::items`).
        if let AppearanceItem::Stroke(s) = &mut layer
            && let Paint::Gradient(g) = &s.paint
        {
            s.paint = named_gradient(g.swatch.as_deref()?, g.angle, self.gradients)?;
        }
        Some(layer)
    }

    /// Fill or stroke `item`, number `n` of its style ([`Self::layer`]), a stroke without the brush or the
    /// arrowheads that aren't read. Adds what it goes without to `left_out`.
    fn layer_in_part(&mut self, n: usize, item: &crate::import::ai::style::StyleItem, left_out: &mut PartNames) -> Option<AppearanceItem> {
        use crate::import::ai::style::{A_FILL, A_STROKE, AN_ARROWHEAD, StyleItem};
        let mut item = item.clone();
        let mut without = vec![];
        let stroked = matches!(item, StyleItem::Stroke { .. });
        if let StyleItem::Stroke { brush, arrows, width, .. } = &mut item {
            if let Some((name, _)) = brush.take_if(|_| self.brush(n).is_none()) {
                without.push(format!("brush `{name}`"));
            }
            for end in arrows.iter_mut().flat_map(|arrows| [&mut arrows.start, &mut arrows.end]) {
                if arrowhead(end, line_width(*width), self.arrowheads).is_none() {
                    *end = None;
                    without.push(AN_ARROWHEAD.to_string());
                }
            }
        }
        let layer = self.layer(n, &item);
        if layer.is_none() {
            without = vec![if stroked { A_STROKE } else { A_FILL }.to_string()];
        }
        without.into_iter().for_each(|part| left_out.add(part));
        layer
    }
}

/// Give `layer`, fill or stroke `n` of art style `st`, its own visibility, transparency, effects and
/// overprint.
fn with_look_of(layer: &mut AppearanceItem, st: &crate::import::ai::style::ArtStyle, n: usize) {
    if let Some(look) = st.looks.get(n) {
        with_look(layer, look);
        *layer.overprint_mut() = look.overprint;
    }
}

/// A graphic style's appearance from art style `st`, on no object: `None` when the style isn't one
/// this reads or names a gradient, pattern, brush or arrowhead that `parts` doesn't have.
/// A style that is one paint is its fill and stroke ([`crate::import::ai::style::ArtStyle::one_paint`]).
/// A style keeps only its gradients' names and angles, so each one's gradient, by VectorCraft's own
/// rule, is fitted to the bounds of whatever object the style is applied to, at its angle.
pub(super) fn appearance_from_art_style(st: &crate::import::ai::style::ArtStyle, parts: &mut StyleParts<'_>) -> Option<Appearance> {
    if !st.plain {
        return None;
    }
    let style_items = match &st.one_paint {
        Some(one) => one.as_ref().ok()?,
        None => &st.items,
    };
    let mut items = vec![];
    for (n, item) in style_items.iter().enumerate() {
        let mut layer = parts.layer(n, item)?;
        with_look_of(&mut layer, st, n);
        items.push(layer);
    }
    Some(Appearance { items, effects: st.effects.clone(), contents_index: st.contents_index })
}

/// What can be read of a graphic style that [`appearance_from_art_style`] doesn't read, and what it
/// goes without: the fills, strokes and effects that aren't read, and the brushes and arrowheads that
/// `parts` doesn't have. `None` when nothing is left, or only effects without the fills and strokes
/// that they are drawn with.
pub(super) fn part_of_art_style(st: &crate::import::ai::style::ArtStyle, parts: &mut StyleParts<'_>) -> Option<(Appearance, Vec<String>)> {
    let mut left_out = PartNames::default();
    let (st, mut paint_left_out) = match &st.partial {
        Some(rest) => {
            rest.left_out.iter().for_each(|part| left_out.add(part.as_str()));
            (&rest.style, rest.paint_left_out)
        }
        None if st.plain => (st, false),
        None => return None,
    };
    let style_items = match &st.one_paint {
        Some(one) => one.as_ref().ok()?,
        None => &st.items,
    };
    let mut items = vec![];
    // How many of the fills and strokes that are read paint below the contents.
    let mut below = 0;
    for (n, item) in style_items.iter().enumerate() {
        let Some(mut layer) = parts.layer_in_part(n, item, &mut left_out) else {
            paint_left_out = true;
            continue;
        };
        with_look_of(&mut layer, st, n);
        items.push(layer);
        below += usize::from(st.contents_index.is_some_and(|at| n < at));
    }
    if items.is_empty() && (paint_left_out || st.effects.is_empty()) {
        return None;
    }
    let mut appearance = Appearance { items, effects: st.effects.clone(), contents_index: None };
    appearance.set_contents_at(below);
    Some((appearance, left_out.names))
}

/// The gradient of `gradients` named `name` at `angle` degrees, fitted to the bounds of the object it
/// paints (`None` when there is no such gradient).
fn named_gradient(name: &str, angle: f64, gradients: &HashMap<String, Gradient>) -> Option<Paint> {
    let mut g = vectorcraft_color::gradient::GradientPaint::new(gradients.get(name)?.clone());
    g.angle = angle;
    Some(Paint::Gradient(Box::new(g)))
}

/// What the reader makes of art style `name` in `section` (the text between `%AI9_BeginArtStyles`
/// and its end), for writers that check a style before they write it.
#[derive(Clone, Debug)]
pub struct StyleRead {
    /// The style's appearance: its gradients are the object's own.
    pub appearance: Appearance,
    /// Type and the Graphic Styles panel read it
    /// ([`crate::import::ai::style::ArtStyle::plain`]). One that isn't is a path's or compound
    /// path's alone ([`Self::path_warp`]).
    pub plain: bool,
    /// An object other than type is read with it ([`crate::import::ai::style::ArtStyle::simple`]).
    pub simple: bool,
    /// A path or compound path can read this stack with its paints placed.
    pub stacked: bool,
    /// An image is read with it where it draws with its Warps and Transforms as its drawn look
    /// ([`crate::import::ai::style::ArtStyle::image_shape`]).
    pub image_shape: bool,
    /// A path or compound path is read with it where its live Warps and the effects on its fills and
    /// strokes draw as its drawn look ([`crate::import::ai::style::ArtStyle::path_warp`]).
    pub path_warp: bool,
    /// It has Effect › Pathfinder effects, which only a group with no fills or strokes is read with.
    pub pathfinder: bool,
    /// It has a gradient on a stroke whose place the drawn look can't tell, which type isn't read with
    /// ([`crate::import::ai::style::ArtStyle::unplaced_gradient_stroke`]).
    pub unplaced_gradient_stroke: bool,
}

/// An opacity, blending mode, isolation and knockout, as a style's blend filter gives them.
pub type ReadTransparency = (f32, BlendMode, bool, Knockout);

/// The names a style list section gives graphic styles, as the reader reads them.
pub fn read_style_list(section: &[u8]) -> Vec<String> {
    crate::import::ai::style::art_style_list(section).iter().map(|raw| obj::text(raw)).filter(|name| !name.is_empty()).collect()
}

/// An art style as the reader parses it ([`parse_art_style`]), which a writer reads on any number of
/// objects ([`read_parsed_style`], [`parsed_moves_with`],
/// [`crate::import::ai::brush::BrushesRead::style_reads`]).
#[derive(Clone, Debug)]
pub struct ParsedStyle {
    pub(in crate::import::ai) style: crate::import::ai::style::ArtStyle,
}

/// Art style `name` of `section` (the text between `%AI9_BeginArtStyles` and its end) as the reader
/// parses it in a file whose raster effects resolution is `ppi`. `None` when the section doesn't
/// define it.
pub fn parse_art_style(section: &[u8], name: &str, ppi: f64) -> Option<ParsedStyle> {
    crate::import::ai::style::art_styles_at(section, ppi).remove(name).map(|style| ParsedStyle { style })
}

/// The color type takes from art style `parsed` when a character's fill or stroke names it (key 5
/// of its paint, `ate`): a style of one paint whose paint is a color with a swatch, at its tint and
/// linked to that swatch ([`crate::import::ai::style::ArtStyle::simple_color`]). `None` for any
/// other style.
pub fn parsed_type_color(parsed: &ParsedStyle) -> Option<&Paint> {
    parsed.style.simple_color.as_ref().map(|(paint, _)| paint)
}

/// The name of the pattern type takes from art style `parsed` when a character's fill or stroke
/// names it (key 5 of its paint, `ate`): a style of one paint whose paint is a pattern placed by a
/// matrix that can be inverted, or that flattens the pattern so that it paints nothing
/// ([`crate::import::ai::style::ArtStyle::simple_pattern`], [`style_pattern`]). `None` for any other
/// style.
pub fn parsed_type_pattern(parsed: &ParsedStyle) -> Option<&str> {
    let crate::import::ai::style::StyleItem::Pattern { name, matrix, .. } = parsed.style.simple_pattern.as_ref()? else { return None };
    let xf = paint::affine(matrix.as_ref()?)?;
    crate::import::ate::pattern_places(&xf).then_some(name.as_str())
}

/// The gradient paint type takes from art style `parsed` when a character's fill or stroke names it
/// (key 5 of its paint, `ate`): a style of one paint whose paint is a gradient placed by a matrix of
/// its own ([`crate::import::ai::style::ArtStyle::simple_gradient`]). `defs` holds the file's
/// gradients by name, and `to_doc` maps art space to the document. `None` for any other style, and
/// for a gradient `defs` doesn't have or that has no extent.
pub fn parsed_type_gradient(parsed: &ParsedStyle, defs: &HashMap<String, Gradient>, to_doc: Affine) -> Option<Paint> {
    parsed.style.simple_gradient.as_ref()?.paint(defs, &Default::default(), to_doc)
}

/// Art style `parsed` as the reader reads it ([`StyleRead`]): [`appearance_from_art_style`], with a
/// style's gradient fills and strokes, bottom first, as `own_gradients`, the object's own, as
/// [`styled`] reads them: on objects other than type the only gradient fill as the object's, and each
/// of several where the drawn look places the gradient of its name, and each gradient on type
/// (`on_type`) where the drawn look places it. A stroke that names a brush is read with that brush's
/// name and without brush settings of its own, as [`styled`] reads it on a path, compound path or type,
/// when the Brushes panel keeps that brush:
/// [`crate::import::ai::brush::BrushesRead::style_reads`] says whether it does, and gives the
/// settings. A pattern is placed as the style places
/// it ([`style_pattern`]), by the name in the style: `tiles` holds the tiles of the file's patterns by
/// that name, and takes art space to the document. `None` when the reader doesn't read it, it paints
/// with a pattern that `tiles` doesn't have, it has more or fewer gradients than `own_gradients`, or,
/// on objects other than type, it has several gradient fills of which one has no name or the name of
/// another. `parsed` is left as it is, for the next object.
pub fn read_parsed_style(
    parsed: &ParsedStyle,
    own_gradients: &[&Paint],
    on_type: bool,
    tiles: Option<(&HashMap<String, Rect>, Affine)>,
) -> Option<StyleRead> {
    use crate::import::ai::style::StyleItem;
    let mut st = parsed.style.clone();
    let plain = st.plain;
    // `appearance_from_art_style` reads plain styles alone, and a path reads one that isn't.
    st.plain |= st.path_warp;
    // Type's gradients of one name are one gradient at one place, which its writer checks.
    let several = !on_type && st.items.iter().filter(|i| matches!(i, StyleItem::Gradient { .. })).count() > 1;
    let mut names = HashSet::new();
    let mut own = own_gradients.iter().copied();
    // The brush names and gradients of strokes, by item; `appearance_from_art_style` reads a style's
    // items in order.
    let mut strokes: Vec<(Option<String>, Option<Paint>)> = vec![];
    for item in &mut st.items {
        let mut stroke = (None, None);
        match item {
            StyleItem::Gradient { name, .. } => {
                if several && !names.insert(name.take()?) {
                    return None;
                }
                *item = StyleItem::Fill(own.next()?.clone());
            }
            StyleItem::Stroke { brush, paint, .. } => {
                stroke.0 = brush.take().map(|(name, _)| name);
                if matches!(paint, Paint::Gradient(_)) {
                    *paint = Paint::None;
                    stroke.1 = Some(own.next()?.clone());
                }
            }
            _ => {}
        }
        strokes.push(stroke);
    }
    if own.next().is_some() {
        return None;
    }
    let (v7, names) = (HashSet::new(), ShownNames::default());
    let mut pattern = |name: &str, matrix: Option<[f64; 6]>, controls: &[f64]| {
        let (tiles, space) = tiles?;
        style_pattern(name, matrix, controls, tiles, &v7, &names, space)
    };
    // No gradient is taken by name: on an object, one that isn't its own is placed where its drawn
    // look has it.
    let (gradients, arrowheads) = (HashMap::new(), HashMap::new());
    let mut parts = StyleParts { gradients: &gradients, arrowheads: &arrowheads, pattern: &mut pattern, brushes: &[] };
    let mut appearance = appearance_from_art_style(&st, &mut parts)?;
    for (item, (brush, paint)) in appearance.items.iter_mut().zip(strokes) {
        if let AppearanceItem::Stroke(s) = item {
            if let Some(brush) = brush {
                s.brush = Some(brush);
                s.brush_uses_width_profile = s.profile.is_some();
            }
            if let Some(paint) = paint {
                s.paint = paint;
            }
        }
    }
    Some(StyleRead {
        appearance,
        plain,
        simple: st.simple,
        stacked: st.stacked,
        image_shape: st.image_shape,
        path_warp: st.path_warp,
        pathfinder: st.pathfinder,
        unplaced_gradient_stroke: parsed.style.unplaced_gradient_stroke(),
    })
}

/// Reads a listed style's appearance and transparency before pattern names are assigned.
/// This is stricter than import and reads no style in part. Returns `None` for a style with an
/// arrowhead symbol, a brush, or an unresolved gradient or pattern.
pub fn read_panel_style(
    parsed: &ParsedStyle,
    gradient: impl Fn(&str) -> Option<Gradient>,
    tiles: &HashMap<String, Rect>,
    space: Affine,
) -> Option<(Appearance, Option<ReadTransparency>)> {
    use crate::import::ai::style::StyleItem;
    let st = &parsed.style;
    if st.scribbled_pattern() {
        return None;
    }
    let style_items = match &st.one_paint {
        Some(one) => one.as_ref().ok()?,
        None => &st.items,
    };
    let named = |item: &StyleItem| {
        let name = match item {
            StyleItem::Gradient { name, .. } => name.as_ref()?,
            StyleItem::Stroke { paint: Paint::Gradient(g), .. } => g.swatch.as_ref()?,
            _ => return None,
        };
        Some((name.clone(), gradient(name)?))
    };
    let gradients: HashMap<String, Gradient> = style_items.iter().filter_map(named).collect();
    let (v7, names) = (HashSet::new(), ShownNames::default());
    let mut pattern = |name: &str, matrix: Option<[f64; 6]>, controls: &[f64]| style_pattern(name, matrix, controls, tiles, &v7, &names, space);
    let arrowheads = HashMap::new();
    let mut parts = StyleParts { gradients: &gradients, arrowheads: &arrowheads, pattern: &mut pattern, brushes: &[] };
    Some((appearance_from_art_style(st, &mut parts)?, st.transparency))
}

/// Is art style `parsed` read on `object` as far as an effect that moves the outline goes: the style
/// has none, or `object` is one [`image_shapes`] reads it on, or one [`moves_with`] does, as
/// [`styled`] checks, with nothing but outlines and solid colors to move ([`moves_plainly`]), so
/// that it is read whatever the drawn look is?
pub fn parsed_moves_with(parsed: &ParsedStyle, object: &Node) -> bool {
    let st = &parsed.style;
    !st.moves_outline() || image_shapes(object, st) || (moves_with(object, st) && moves_plainly(object, paints_gradient(st)))
}

/// A style's stroke as an appearance item, its arrowheads the heads of `arrowheads` by symbol
/// name, each tip on its end of the path (where [`heads_placed`] finds the file draws them on an
/// object; a graphic style keeps that). `None` for a fill, or for a stroke
/// whose arrowhead symbol has no head there or whose head's weight would be under the least one
/// draws at ([`StrokeLayer::arrow_weight`]), so the head would draw larger than in the file.
fn stroke_layer(item: &crate::import::ai::style::StyleItem, arrowheads: &HashMap<String, Option<Arc<CustomArrowhead>>>) -> Option<AppearanceItem> {
    let crate::import::ai::style::StyleItem::Stroke { paint, width, cap, join, miter, dash, profile, align, gradient_mode, brush, arrows, .. } = item
    else {
        return None;
    };
    let mut layer = StrokeLayer::new(paint.clone(), line_width(*width));
    (layer.cap, layer.join, layer.miter_limit, layer.dash, layer.profile, layer.align) = (*cap, *join, *miter, dash.clone(), profile.clone(), *align);
    layer.gradient_mode = *gradient_mode;
    layer.brush = brush.as_ref().map(|(name, _)| name.clone());
    layer.brush_uses_width_profile = layer.brush.is_some() && layer.profile.is_some();
    if let Some(arrows) = arrows {
        let head = |end| arrowhead(end, layer.width, arrowheads);
        let ((start, start_pct), (end, end_pct)) = (head(&arrows.start)?, head(&arrows.end)?);
        (layer.start_arrow, layer.end_arrow, layer.arrow_scale, layer.arrow_align) = (start, end, (start_pct, end_pct), ArrowAlign::Tip);
    }
    Some(AppearanceItem::Stroke(layer))
}

/// The head and the scale, in percent, that `end` of a stroke `width` wide has, by its symbol's name and
/// scale: `None` as [`stroke_layer`] says, and no head for an end without one.
fn arrowhead(
    end: &Option<(String, f64)>,
    width: f64,
    arrowheads: &HashMap<String, Option<Arc<CustomArrowhead>>>,
) -> Option<(Option<Arrowhead>, f64)> {
    let Some((name, pct)) = end else { return Some((None, 100.0)) };
    let head = arrowheads.get(name)?.clone()?;
    (width * pct / 100.0 >= StrokeLayer::LEAST_ARROW_WEIGHT).then_some((Some(Arrowhead::Custom(head)), *pct))
}

/// Give `layer` a fill's or stroke's own visibility, transparency and effects.
fn with_look(layer: &mut AppearanceItem, look: &crate::import::ai::style::ItemLook) {
    match layer {
        AppearanceItem::Fill(f) => (f.visible, f.opacity, f.blend, f.effects) = (look.visible, look.opacity, look.blend, look.effects.clone()),
        AppearanceItem::Stroke(s) => (s.visible, s.opacity, s.blend, s.effects) = (look.visible, look.opacity, look.blend, look.effects.clone()),
    }
}

/// Remove from `n` the text slots of the type its look draws ([`super::is_look_slot`]), in its groups
/// too. Returns how many there were.
fn strip_look_type(n: &mut Node) -> usize {
    let mut count = 0;
    if let Some(children) = n.children_mut() {
        let before = children.len();
        children.retain(|c| !super::is_look_slot(c.name.as_deref()));
        count = before - children.len();
        for c in children.iter_mut().filter(|c| c.children().is_some_and(|k| !k.is_empty())) {
            count += strip_look_type(Arc::make_mut(c));
        }
    }
    count
}

/// Remove from `n` the children read from `%_` lines (`hidden`: the object itself, not its look),
/// apart from the text slots in `kept_type` ([`Reader::kept_type`]).
fn strip(n: &mut Node, hidden: &HashSet<NodeId>, kept_type: &HashSet<NodeId>) {
    if let Some(children) = n.children_mut() {
        children.retain(|c| !hidden.contains(&c.id) || kept_type.contains(&c.id));
        for c in children.iter_mut() {
            strip(Arc::make_mut(c), hidden, kept_type);
        }
    }
}

/// What `n`, an object that came in in place of its drawn look or steps, holds was read from `%_`
/// lines and is art of its own, so it leaves `hidden`. Its text slots stay there and go into
/// `kept_type` ([`Reader::kept_type`]).
pub(super) fn keep_contents(n: &Node, hidden: &mut HashSet<NodeId>, kept_type: &mut HashSet<NodeId>) {
    for c in n.children().into_iter().flatten() {
        if slot_of(c.name.as_deref()).is_none() {
            hidden.remove(&c.id);
        } else if hidden.contains(&c.id) {
            kept_type.insert(c.id);
        }
        keep_contents(c, hidden, kept_type);
    }
}

/// Whether `n` holds anything that draws, apart from the children read from `%_` lines (`hidden`):
/// a path or a compound path with a paint of its own, or a node other than a group or those.
pub(super) fn draws(n: &Node, hidden: &HashSet<NodeId>) -> bool {
    draws_with(n, hidden, false)
}

/// [`draws`] for a drawn look, a hidden one with every object in it shown.
pub(super) fn draws_as_shown(look: &Node, hidden: &HashSet<NodeId>) -> bool {
    draws_with(look, hidden, !look.visible)
}

/// [`draws`], with the hidden children counted too when `all`.
fn draws_with(n: &Node, hidden: &HashSet<NodeId>, all: bool) -> bool {
    if hidden.contains(&n.id) {
        return false;
    }
    let paints = n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none());
    match (&n.kind, n.children()) {
        (NodeKind::Compound { .. }, Some(children)) => paints && children.iter().any(|c| (all || c.visible) && !hidden.contains(&c.id)),
        (NodeKind::Group { .. }, Some(children)) => children.iter().any(|c| (all || c.visible) && draws_with(c, hidden, all)),
        (NodeKind::Path { .. }, _) => paints,
        _ => true,
    }
}

/// [`draws_with`], without the objects at 0% opacity in the groups of `n` and the fills and strokes at
/// 0% opacity of paths and compound paths. A group whose own fill or stroke shows draws it on the paths,
/// compound paths and type in it, also on those without paint and those at 0% opacity.
pub(super) fn draws_opaque(n: &Node, hidden: &HashSet<NodeId>, all: bool) -> bool {
    draws_opaque_with(n, hidden, all, (true, false))
}

/// [`draws_opaque`] for an object in groups. `opaque`: neither it nor a group around it is at 0% opacity.
/// `painted`: a group around it shows a fill or stroke of its own.
fn draws_opaque_with(n: &Node, hidden: &HashSet<NodeId>, all: bool, (opaque, painted): (bool, bool)) -> bool {
    let paints = || opaque && n.appearance.items.iter().any(|i| item_shows(i) && !i.paint().is_none());
    if hidden.contains(&n.id) {
        return false;
    }
    match (&n.kind, n.children()) {
        (NodeKind::Group { .. }, Some(children)) => {
            let painted = painted || paints();
            children.iter().any(|c| (all || c.visible) && draws_opaque_with(c, hidden, all, (opaque && c.opacity > 0.0, painted)))
        }
        (NodeKind::Path { .. } | NodeKind::Compound { .. }, _) => (painted && !n.is_guide()) || (draws_with(n, hidden, all) && paints()),
        (NodeKind::Text(_), _) => opaque || painted,
        _ => opaque && draws_with(n, hidden, all),
    }
}

/// Whether `st` has a Calligraphic brush with a setting that varies with the pen, or an Art brush that
/// has two different pen widths and follows no width profile.
fn follows_pen(st: &crate::import::ai::style::ArtStyle) -> bool {
    use crate::import::ai::brush::PathBrush;
    use crate::import::ai::style::StyleItem;
    st.items.iter().any(|i| match i {
        StyleItem::Stroke { brush: Some((_, PathBrush::Calligraphic { settings: c, .. })), .. } => {
            c.modes().iter().zip(c.variation).any(|(m, v)| m.follows_pen() && v != 0.0)
        }
        StyleItem::Stroke { brush: Some((_, PathBrush::Art(s))), profile: None, .. } => crate::import::ai::brush::follows_pen(s),
        _ => false,
    })
}

/// Whether `n` is a path or compound path.
fn is_outline(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
}

/// Whether `object` is a path or compound path that `st` warps, shown or hidden.
fn warps_path(object: &Node, st: &crate::import::ai::style::ArtStyle) -> bool {
    st.path_warp && is_outline(object)
}

/// Whether `object` is a path or compound path with an effect of `st` on a fill or stroke, shown or hidden.
fn has_row_effects(object: &Node, st: &crate::import::ai::style::ArtStyle) -> bool {
    is_outline(object) && st.looks.iter().any(|l| !l.effects.is_empty())
}

/// Is `n` what a drawn look is: a group of paths, or one image where an effect (a blur, a shadow) rasterizes it?
fn draws_as_look(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Image(_))
}

/// Does `object`, which lacks `missing` of what its drawn look `look` shows, still draw as that look with style `st`? An
/// object in it that isn't read keeps it from that, and so does a fill or stroke whose pattern isn't read or whose gradient
/// isn't defined, unless the style gives a path or compound path its fills and strokes. Where the look draws as many paths
/// that are in `partly_read` ([`Reader::partly_read`]), it lacks the gradients too, and the two draw the same paint there.
fn draws_without(object: &Node, st: &crate::import::ai::style::ArtStyle, missing: Missing, look: &Node, partly_read: &HashSet<NodeId>) -> bool {
    let paints = is_outline(object) && !st.items.is_empty();
    missing.objects == 0
        && (missing.patterns == 0 || paints)
        && (missing.gradients == 0 || paints || partial_outlines(look, partly_read) >= missing.gradients)
}

/// How many paths and compound paths in `partly_read` `n` draws when shown, itself included.
fn partial_outlines(n: &Node, partly_read: &HashSet<NodeId>) -> usize {
    usize::from(is_outline(n) && partly_read.contains(&n.id))
        + n.drawn_children().filter(|c| c.opacity > 0.0).map(|c| partial_outlines(c, partly_read)).sum::<usize>()
}

/// Whether `n` draws when shown, skipping hidden or fully transparent children of its groups and
/// fully transparent fills and strokes, regardless of `n`'s own opacity.
pub(super) fn draws_shown(n: &Node) -> bool {
    match (&n.kind, n.children()) {
        (NodeKind::Group { .. }, Some(children)) => children.iter().any(|c| c.visible && c.opacity > 0.0 && draws_shown(c)),
        (NodeKind::Path { .. } | NodeKind::Compound { .. }, _) => {
            draws(n, &HashSet::new()) && n.appearance.items.iter().any(|i| i.visible() && i.opacity() > 0.0 && !i.paint().is_none())
        }
        _ => draws(n, &HashSet::new()),
    }
}

/// Whether ASCII85 data in comment lines, up to its `~>`, follows the entry keyed `key` of a
/// dictionary of type `ty`: the `/ASCII85Decode` of a `/Binary` dictionary or a text document, or a
/// non-native art object's (`/ForeignObject`'s) or never updated text's ([`LEGACY_TEXT`]) `/Data`.
pub(super) fn ascii85_follows(ty: &str, key: Option<&str>) -> bool {
    matches!(
        (ty, key),
        ("Binary" | "AI11TextDocument" | "AI11UndoFreeTextDocument", Some("ASCII85Decode")) | ("ForeignObject" | LEGACY_TEXT, Some("Data"))
    )
}

/// The dictionaries (`/Type :` … `;`) a scan of tokens passes that the reader doesn't read, kept to
/// tell where an entry's ASCII85 data follows ([`ascii85_follows`]), so the scan can skip past it
/// as the reader does: a `(` on a `%_` line of the data would otherwise open a string.
#[derive(Clone, Default)]
pub(super) struct Dictionaries<'s> {
    /// The open dictionaries' types, innermost last, up to [`MAX_DEPTH`].
    types: Vec<&'s [u8]>,
    /// How many more are open inside the last of `types`.
    deeper: usize,
    /// The name just before the token taken.
    name: Option<&'s [u8]>,
    /// Whether the string just before the token taken is a key that ASCII85 data follows.
    string_key: bool,
    /// The end markers of the sections being scanned (`None`: no section) where the rest of the data
    /// had no `~>` or marker to stop at, so they aren't searched for again in those sections.
    no_end: Vec<Option<String>>,
}

/// Is `line` a comment with a marker of `section`, the begin and end markers of the section being
/// scanned (no begin marker when it's empty)?
pub(super) fn section_marker(line: &[u8], section: Option<(&str, &str)>) -> bool {
    let Some((comment, (begin, end))) = line.strip_prefix(b"%").zip(section) else { return false };
    let comment = String::from_utf8_lossy(comment);
    let marker = super::marker(&comment);
    marker == end || (!begin.is_empty() && marker == begin)
}

/// Where the ASCII85 data at the start of `rest` stops: just past its `~>` (on one line or split
/// across two, [`crate::import::lex::ascii85_end`]), or at the comment that
/// comes first with a marker of `section`, the begin and end markers of the section being scanned
/// (no begin marker when it's empty). A line of the data that reads as one of them counts as the
/// marker. `None` when `rest` has neither.
fn data_end(rest: &[u8], section: Option<(&str, &str)>) -> Option<usize> {
    let mut at = 0;
    for line in rest.split(|b| matches!(b, b'\r' | b'\n')) {
        // The first line is what is left of the key's line, where a `%` starts no marker.
        if at > 0 && section_marker(line, section) {
            return Some(at);
        }
        // The `~>` may be split: `~` ends this line and the next starts with `%>`.
        let window = rest.get(at..(at + line.len() + 4).min(rest.len())).unwrap_or_default();
        if let Some(stop) = crate::import::lex::ascii85_end(window).filter(|e| e.start < line.len()) {
            return Some(at + stop.end);
        }
        at += line.len() + 1;
    }
    None
}

impl<'s> Dictionaries<'s> {
    /// Take `tok`, the token `lex` just gave, and skip the ASCII85 data that follows it, up to where
    /// [`data_end`] stops for `section`, so the scan still finds that section's markers. Data of text
    /// that was never updated with no end of its own stops as [`legacy_data_end`] says, or at the
    /// section's marker when that comes first.
    pub(super) fn pass(&mut self, tok: &super::Tok<'s>, lex: &mut super::Lexer<'s>, section: Option<(&str, &str)>) {
        let end = section.map(|(_, end)| end);
        let follows = self.data_follows(tok);
        if follows && self.types.last().is_some_and(|ty| *ty == LEGACY_TEXT.as_bytes()) {
            lex.seek(lex.offset() + legacy_data_end(lex.rest(), section));
        } else if follows && !self.no_end.iter().any(|e| e.as_deref() == end) {
            match data_end(lex.rest(), section) {
                Some(stop) => lex.seek(lex.offset() + stop),
                None => self.no_end.push(end.map(str::to_owned)),
            }
        }
    }

    /// Take the next token → whether ASCII85 data follows it.
    fn data_follows(&mut self, tok: &super::Tok<'s>) -> bool {
        // Comments between a name and what follows it are passed over, as the reader passes them.
        if matches!(tok, super::Tok::Comment(_)) {
            return false;
        }
        let name = self.name.take();
        let string_key = std::mem::take(&mut self.string_key);
        match tok {
            super::Tok::Name(n) => self.name = Some(n),
            // A string keys an entry as a name does, but gives a dictionary no type.
            super::Tok::Str(s) | super::Tok::Hex(s) => self.string_key = self.keys_data(s),
            super::Tok::Word(b":") if self.types.len() < MAX_DEPTH => self.types.push(name.unwrap_or_default()),
            super::Tok::Word(b":") => self.deeper = self.deeper.saturating_add(1),
            super::Tok::Word(b";") if self.deeper > 0 => self.deeper -= 1,
            super::Tok::Word(b";") => {
                self.types.pop();
            }
            super::Tok::Word(b",") => return string_key || name.is_some_and(|key| self.keys_data(key)),
            _ => {}
        }
        false
    }

    /// Whether ASCII85 data follows an entry keyed `key` of the innermost dictionary.
    fn keys_data(&self, key: &[u8]) -> bool {
        let Some(ty) = self.types.last().filter(|_| self.deeper == 0) else { return false };
        let (Ok(ty), Ok(key)) = (std::str::from_utf8(ty), std::str::from_utf8(key)) else { return false };
        ascii85_follows(ty, Some(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_doc::ImageObject;

    /// The copies of a fill take a check, but not those of one at 0% opacity, which draws none.
    #[test]
    fn copies_of_a_fill_at_no_opacity_take_no_check() {
        use crate::import::ai::CopyChecks;

        let object = Node::group(NodeId(1), vec![]);
        for (opacity, takes) in [(1.0, true), (0.5, true), (0.0, false)] {
            let mut fill = FillLayer::new(Paint::solid(default_black(ColorMode::Rgb)));
            fill.opacity = opacity;
            fill.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"copies": 2}), visible: true });
            let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            let mut left = CopyChecks::ALL;
            assert!(take_checks(&object, &appearance, false, &mut 0, &mut left), "{opacity}");
            assert_eq!(left != CopyChecks::ALL, takes, "{opacity}");
            assert_eq!(take_checks(&object, &appearance, false, &mut 0, &mut CopyChecks::default()), !takes, "{opacity}: none left");
        }
    }

    #[test]
    fn shown_effect_lengths_stay_within_the_scaled_limits() {
        // GUARDS: an effect on the whole object wasn't checked, so its length stopped at the limit.
        use serde_json::json;

        let scale = 2.0;
        let on_object = |effect: &Effect| Appearance { effects: vec![effect.clone()], ..Default::default() };
        let appearance = |effect, visible| {
            let mut fill = FillLayer::new(Paint::solid(default_black(ColorMode::Rgb)));
            fill.visible = visible;
            fill.effects.push(effect);
            Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }
        };
        let cases: [(&str, &str, f64); _] = [
            ("stylize.dropShadow", "blur", 1000.0),
            ("stylize.dropShadow", "x", 10_000.0),
            ("stylize.dropShadow", "y", -10_000.0),
            ("stylize.innerGlow", "blur", 1000.0),
            ("stylize.outerGlow", "blur", 1000.0),
            ("stylize.feather", "radius", 1000.0),
            ("blur.gaussian", "radius", vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS),
            (vectorcraft_effects::RASTERIZE, "addAround", vectorcraft_doc::rastersettings::MAX_ADD_AROUND),
        ];
        for (id, key, limit) in cases {
            let mut params = if id == "stylize.dropShadow" { json!({"blur": 0, "x": 0, "y": 0}) } else { json!({}) };
            params[key] = json!(limit / scale);
            let mut effect = Effect { id: id.into(), params, visible: true };
            assert!(effect_lengths_in_range(&on_object(&effect), scale), "{id} {key} at the limit, on the object");
            assert!(effect_lengths_in_range(&appearance(effect.clone(), true), scale), "{id} {key} at the limit");
            // A length rounded in the file.
            effect.params[key] = json!((limit + limit.signum() * 1e-4) / scale);
            assert!(effect_lengths_in_range(&on_object(&effect), scale), "{id} {key} rounded past the limit");
            effect.params[key] = json!((limit + limit.signum()) / scale);
            assert!(!effect_lengths_in_range(&on_object(&effect), scale), "{id} {key} past the limit, on the object");
            assert!(!effect_lengths_in_range(&appearance(effect, true), scale), "{id} {key} past the limit");
        }

        let mut feather = Effect { id: "stylize.feather".into(), params: json!({"radius": 501}), visible: false };
        assert!(effect_lengths_in_range(&on_object(&feather), scale), "an effect on the object that is off");
        assert!(effect_lengths_in_range(&appearance(feather.clone(), true), scale), "an effect that is off");
        feather.visible = true;
        assert!(effect_lengths_in_range(&appearance(feather, false), scale), "an effect on a hidden fill");
    }

    /// [`super::draws_look_outline`] for a look that shows what `object` paints, with all of it
    /// compared.
    fn draws_look_outline(object: &Node, appearance: &Appearance, look: &Node, checks: &mut OutlineChecks) -> bool {
        super::draws_look_outline(object, appearance, look, &|_| true, true, checks)
    }

    /// Radial gradients lie at the same place when their ellipses do, whichever of its points or axes
    /// each gives, and not when the ellipses are further apart than the numbers round to; the same
    /// whichever comes first. Linear ones, however short, must run the same way.
    #[test]
    fn radial_gradients_lie_at_the_same_place_when_their_ellipses_do() {
        use vectorcraft_color::gradient::{GradientGeom, GradientKind, GradientPaint};
        let start = craft_geom::Point::new(50.0, 20.0);
        let placed = |kind: GradientKind, x: f64, y: f64, aspect: f64| {
            let geom = GradientGeom { start, end: start + Vec2::new(x, y), aspect, focal: None };
            GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient { kind, ..Gradient::default() }) }
        };
        let radial = |x: f64, y: f64, aspect: f64| placed(GradientKind::Radial, x, y, aspect);
        let turned = 100.0 * Vec2::from_angle(0.7);
        for (a, b, same, what) in [
            (radial(100.0, 0.0, 1.0), radial(turned.x, turned.y, 1.0), true, "a circle"),
            (radial(100.0, 0.0, 0.5), radial(-100.0, 0.0, 0.5), true, "the other side"),
            (radial(100.0, 0.0, 0.5), radial(0.0, 50.0, 2.0), true, "the other axis"),
            (radial(100.0, 0.0, 0.5), radial(0.0, 100.0, 0.5), false, "turned"),
            (radial(100.0, 0.0, 0.5), radial(100.0, 0.0, 0.51), false, "wider"),
            (radial(10000.0, 0.0, 0.9995), radial(0.0, 10000.0, 0.9988), false, "nearly circles, points apart"),
            (radial(100.0, 0.0, 1.0), radial(100.5, 0.0, 1.0), false, "longer"),
            (placed(GradientKind::Linear, 100.0, 0.0, 1.0), placed(GradientKind::Linear, -100.0, 0.0, 1.0), false, "a line back"),
            (placed(GradientKind::Linear, 100.0, 0.0, 1.0), placed(GradientKind::Linear, 100.0, 0.005, 1.0), true, "a line rounded"),
            (placed(GradientKind::Linear, 0.004, 0.0, 1.0), placed(GradientKind::Linear, -0.004, 0.0, 1.0), false, "a short line back"),
            (placed(GradientKind::Linear, 0.004, 0.0, 1.0), placed(GradientKind::Linear, 0.0, 0.004, 1.0), false, "a short line turned"),
            (placed(GradientKind::Linear, 0.004, 0.0, 1.0), placed(GradientKind::Linear, 0.0075, 0.0, 1.0), true, "a short line rounded"),
        ] {
            assert_eq!((same_place(&a, &b), same_place(&b, &a)), (same, same), "{what}: {a:?} {b:?}");
        }
    }

    /// A gradient whose name the file defines again with other stops isn't at one place in the look.
    #[test]
    fn gradients_of_one_name_and_other_stops_are_not_one_placement() {
        use vectorcraft_color::gradient::{GradientGeom, GradientPaint};
        let geom = GradientGeom { start: (0.0, 0.0).into(), end: (10.0, 0.0).into(), aspect: 1.0, focal: None };
        let sky = |midpoint: f32| {
            let mut gradient = Gradient::default();
            gradient.stops[0].midpoint = midpoint;
            Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), swatch: Some("Sky".into()), ..GradientPaint::new(gradient) }))
        };
        for (other, conflicts) in [(0.5, 0), (0.25, 1)] {
            let look = Node::group(NodeId(1), vec![square(2, sky(0.5)), square(3, sky(other))]);
            let (mut placed, mut moved) = (HashMap::new(), HashMap::new());
            placed_paints(&look, &mut placed, &mut moved, false, &|_| true, &|_| true, 0);
            assert_eq!((placed.len(), moved.len()), (1, conflicts), "{other}");
        }
    }

    #[test]
    fn gradients_along_or_across_a_stroke_dont_place_a_gradient() {
        use vectorcraft_color::gradient::GradientPaint;
        let sky = |angle| Paint::Gradient(Box::new(GradientPaint { angle, swatch: Some("Sky".into()), ..GradientPaint::new(Gradient::default()) }));
        for mode in [StrokeGradientMode::Along, StrokeGradientMode::Across] {
            let stroke = StrokeLayer { gradient_mode: mode, ..StrokeLayer::new(sky(0.0), 2.0) };
            let mut look = Node::group(NodeId(1), vec![]);
            look.appearance.items.push(AppearanceItem::Stroke(stroke));
            let (mut placed, mut moved) = (HashMap::new(), HashMap::new());
            placed_paints(&look, &mut placed, &mut moved, false, &|_| true, &|_| true, 0);
            assert!(placed.is_empty() && moved.is_empty(), "{mode:?}");

            let fill = sky(30.0);
            look.appearance.items.push(AppearanceItem::Fill(FillLayer::new(fill.clone())));
            placed_paints(&look, &mut placed, &mut moved, false, &|_| true, &|_| true, 0);
            assert_eq!(placed.get("Sky"), Some(&fill), "{mode:?}");
            assert!(moved.is_empty(), "{mode:?}");
        }
    }

    /// A gradient fitted to an object of the look is where that object draws it: at more than one place on objects apart,
    /// and across the width of a stroke on a stroke.
    #[test]
    fn a_gradient_fitted_to_an_object_of_the_look_is_placed_on_that_object() {
        // GUARDS: a fitted gradient had no place, and the object with the look fitted it to its own bounds.
        use vectorcraft_color::gradient::GradientPaint;
        let sky = || Paint::Gradient(Box::new(GradientPaint { swatch: Some("Sky".into()), ..GradientPaint::new(Gradient::default()) }));
        let on = |id: u64, x: f64, appearance: Appearance| {
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), appearance))
        };
        let filled = |id: u64, x: f64| on(id, x, Appearance::basic(sky(), Paint::None, 0.0));
        let stroked = on(4, 20.0, Appearance::basic(Paint::None, sky(), 2.0));
        let ends = |paint: Option<&Paint>| match paint {
            Some(Paint::Gradient(g)) => g.geom.map(|geom| (geom.start.x, geom.end.x)),
            _ => None,
        };
        for (members, first, other) in [
            (vec![filled(2, 20.0)], (20.0, 30.0), None),
            (vec![filled(2, 20.0), filled(3, 20.0)], (20.0, 30.0), None),
            (vec![filled(2, 20.0), filled(3, 50.0)], (20.0, 30.0), Some((50.0, 60.0))),
            (vec![stroked], (19.0, 31.0), None),
        ] {
            let look = Node::group(NodeId(1), members);
            let (mut placed, mut moved) = (HashMap::new(), HashMap::new());
            placed_paints(&look, &mut placed, &mut moved, false, &|_| true, &|_| true, 0);
            assert_eq!((ends(placed.get("Sky")), ends(moved.get("Sky"))), (Some(first), other), "{look:?}");
        }
    }

    fn square(id: u64, fill: Paint) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0)))
    }

    #[test]
    fn derived_paint_unlocks_with_its_retained_group() {
        use super::super::containers::TypePaint;
        use crate::import::ai::read::types::GState;

        let mut reader = Reader::new(&[]);
        let inherited = GState { locked: true, lock_origin: Some(1), ..GState::default() };
        let own = GState { lock_origin: Some(2), ..inherited.clone() };
        let kind = square(2, Paint::None).kind.clone();
        let fill = Paint::solid(vectorcraft_color::Color::BLACK);
        let painted = |reader: &mut Reader<'_>, gs: &GState| {
            let mut node = reader.new_node(kind.clone(), gs);
            node.appearance = Appearance::basic(fill.clone(), Paint::None, 0.0).into();
            node
        };
        let mut clipping_path = painted(&mut reader, &inherited);
        clipping_path.set_clipping_path(true);
        let detached = reader.fill_apart(&mut clipping_path).unwrap().expect("the detached fill");

        let text = vectorcraft_doc::TextObject::point(kurbo::Point::ORIGIN, "A", Default::default());
        let mut text = reader.new_node(NodeKind::Text(Box::new(text)), &inherited);
        text.appearance = Appearance::basic(fill.clone(), Paint::None, 0.0).into();
        let mut paint = TypePaint::default();
        reader.take_type_paint(Some(&mut text), None, &mut paint, &inherited, false).unwrap();
        let [text_paint] = paint.under.as_slice() else { panic!("{paint:?}") };
        assert!(detached.locked && text_paint.locked);

        let independent = painted(&mut reader, &own);
        let children = vec![Arc::new(detached), Arc::new(text_paint.clone()), Arc::new(independent)];
        let mut group = reader.new_node(NodeKind::Group { children, clip: false }, &inherited);
        remove_inherited_look_locks(&mut group, &reader.lock_origins);

        assert!(group.locked);
        assert_eq!(group.children().unwrap().iter().map(|c| c.locked).collect::<Vec<_>>(), [false, false, true]);
    }

    /// Refused outline-dependent effects leave the path and drawing budgets for later comparisons.
    #[test]
    fn refused_brush_effects_leave_checks_for_later_paths() {
        use super::super::super::brush::{BRUSH_CHECKS_MADE, ChecksLeft};

        let object = square(1, Paint::solid(vectorcraft_color::Color::BLACK));
        let sections = HashMap::new();
        let art = HashMap::new();
        let sources = (&sections, &art);
        for id in ["stylize.feather", "stylize.innerGlow"] {
            for imaged in [false, true] {
                let mut appearance = object.appearance.clone();
                appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
                let mut left = ChecksLeft::all();
                let before = (left.paths, left.work);
                let checks = BRUSH_CHECKS_MADE.get();
                for _ in 0..before.0 {
                    assert!(drawn_with_brushes((&object, &object), (&appearance, imaged), |_| None, sources, NodeId(2), &mut left).is_none());
                }
                assert_eq!((left.paths, left.work), before, "{id}, imaged: {imaged}");
                assert_eq!(BRUSH_CHECKS_MADE.get(), checks);
                assert!(drawn_with_brushes((&object, &object), (&object.appearance, false), |_| None, sources, NodeId(2), &mut left).is_some());
                assert_eq!(left.paths, before.0 - 1);
                assert!(left.work < before.1);
            }
        }
    }

    /// The Transform `distort.transform` that makes `copies` copies, each 20 pt to the right of the last.
    fn copying(copies: usize) -> Effect {
        Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20.0, "copies": copies}), visible: true }
    }

    /// The copies of a path are compared as what its brush draws when a brushed stroke of it shows, but not
    /// beside another stroke that shows with an arrowhead.
    #[test]
    fn copies_beside_an_arrowhead_are_not_compared_as_brush_pieces() {
        let object = square(1, Paint::None);
        let plain = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        let brushed = StrokeLayer { brush: Some("Round".into()), ..plain.clone() };
        let headed = StrokeLayer { end_arrow: Some(Arrowhead::Triangle), ..plain.clone() };
        let hidden = |s: &StrokeLayer| StrokeLayer { visible: false, ..s.clone() };
        let compared = |strokes: &[&StrokeLayer], copies: usize| {
            let items = strokes.iter().map(|s| AppearanceItem::Stroke((*s).clone())).collect();
            copies_brushes(&object, &Appearance { items, effects: vec![copying(copies)], ..Appearance::default() })
        };
        assert_eq!([compared(&[&brushed], 2), compared(&[&brushed], 0), compared(&[&plain], 2)], [true, false, false]);
        assert_eq!([compared(&[&brushed, &plain], 2), compared(&[&brushed, &headed], 2)], [true, false], "another stroke");
        assert_eq!([compared(&[&brushed, &hidden(&headed)], 2), compared(&[&hidden(&brushed)], 2)], [true, false], "a hidden stroke");
    }

    /// Copies that each have a shadow of their own can't be drawn as the pieces of a brush, and those of an
    /// object with one shadow for all can.
    #[test]
    fn copies_with_a_shadow_each_are_not_drawn_with_brushes() {
        use super::super::super::brush::ChecksLeft;

        let object = square(1, Paint::solid(vectorcraft_color::Color::BLACK));
        let shadow = || Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true };
        let (sections, art) = (HashMap::new(), HashMap::new());
        let drawn = |effects: Vec<Effect>| {
            let appearance = Appearance { items: object.appearance.items.clone(), effects, ..Appearance::default() };
            let mut left = ChecksLeft::all();
            drawn_with_brushes((&object, &object), (&appearance, true), |_| None, (&sections, &art), NodeId(2), &mut left).is_some()
        };
        assert_eq!([drawn(vec![copying(1), shadow()]), drawn(vec![shadow(), copying(1)])], [true, false]);
    }

    /// Drawing an object with its copies is refused before any is made when they need more work than is left.
    #[test]
    fn copies_past_the_work_left_are_not_made() {
        use super::super::super::brush::ChecksLeft;

        let object = square(1, Paint::solid(vectorcraft_color::Color::BLACK));
        let appearance = Appearance { items: object.appearance.items.clone(), effects: vec![copying(99)], ..Appearance::default() };
        let (sections, art) = (HashMap::new(), HashMap::new());
        // A square and its four anchors count 5, so it and 99 copies count 500.
        let drawn = |work: usize| {
            let mut left = ChecksLeft { work, ..ChecksLeft::all() };
            let drawn = drawn_with_brushes((&object, &object), (&appearance, false), |_| None, (&sections, &art), NodeId(2), &mut left);
            (drawn.is_some(), left.work == work)
        };
        assert_eq!(drawn(499), (false, true), "none is made");
        assert_eq!(drawn(100_000), (true, false), "enough work");
    }

    /// A look kept for an object in a mask holds none of the other objects with a look kept: each has its
    /// own look in its place, in a mask of the look or of such an object too, with the state the object has
    /// there and the mark of the art of a compact unlinked mask.
    #[test]
    fn a_kept_look_holds_the_looks_of_the_objects_in_it() {
        let red = || Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let drawn = |id: u64| Node::group(NodeId(id), vec![square(id + 1, red())]);
        let mut waiting = std::collections::BTreeMap::from([1, 2, 6].map(|id| (NodeId(id), drawn(10 * id))));
        let masked_by = |id: u64, art: u64| {
            let mut art = Node::clone(&square(art, red()));
            art.extras_mut().compact_unlinked_mask = true;
            let mut n = Node::clone(&square(id, red()));
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            n
        };
        // One piece of this look has a mask and the other has none, so the look needs the object's.
        waiting.get_mut(&NodeId(1)).unwrap().children_mut().unwrap().push(Arc::new(masked_by(12, 13)));
        let mut faded = masked_by(1, 6);
        faded.opacity = 0.5;
        let look = Node::group(NodeId(4), vec![Arc::new(faded), Arc::new(masked_by(3, 2))]);
        let kept = waiting_look(&look, &square(9, red()), None, (&HashMap::new(), &HashSet::new()), &waiting, &HashSet::new());
        assert_eq!(kept.id, NodeId(4));
        assert!(!holds_waiting(&kept, &waiting, 0));
        let [first, second] = kept.children().unwrap().as_slice() else { panic!("{kept:#?}") };
        let art = |n: &Node| {
            let art = &n.extras().mask.as_ref().unwrap().art;
            (art.id, art.extras().compact_unlinked_mask)
        };
        assert_eq!((first.id, first.opacity, art(first)), (NodeId(10), 0.5, (NodeId(60), true)));
        assert_eq!((second.id, art(second)), (NodeId(3), (NodeId(20), true)));
    }

    /// Type that is hidden by a state of its own stays hidden in the group that it shares with its drawn look
    /// for its opacity mask, where the hidden object around the group shows what it holds.
    #[test]
    fn a_group_for_the_mask_of_hidden_type_keeps_the_types_own_state() {
        // GUARDS: the group had no state of its own, and the hidden type showed with it.
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        for own in [Some(false), None] {
            let mut reader = Reader::new(&[]);
            reader.open(Kind::Group, false).unwrap();
            let mut look = Node::group(NodeId(901), vec![square(902, black())]);
            let mut slot = Node::clone(&square(903, Paint::None));
            slot.name = Some(format!("{}7:0", super::super::document::TEXT_SLOT));
            slot.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(&square(904, black())), true)));
            (look.visible, slot.visible) = (false, false);
            reader.hidden_ids.insert(slot.id);
            reader.own_states.extend(own.map(|own| (slot.id, own)));
            reader.frames.last_mut().unwrap().children = vec![look, slot];
            reader.set_after_object(true);
            reader.style_marker(&[V::Num(1.0), V::Str(b"Unlisted".to_vec())], false);
            let held = std::mem::take(&mut reader.frames.last_mut().unwrap().children);
            let [group] = held.as_slice() else { panic!("{held:#?}") };
            assert_eq!(group.children().unwrap().iter().map(|n| n.id.0).collect::<Vec<_>>(), [901, 903], "{own:?}");
            let mut outer = Node::group(NodeId(905), held.into_iter().map(Arc::new).collect());
            outer.visible = false;
            show_look_members(&mut outer, &reader.own_states, &reader.joined_hidden);
            assert_eq!(outer.children().unwrap()[0].visible, own.is_none(), "{own:?}");
        }
    }

    /// A look kept for an object of a mask whose art isn't on `%_` lines leaves out the objects in it that
    /// are, as they are the objects themselves and not their looks.
    #[test]
    fn a_kept_look_leaves_out_the_copies_in_it() {
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let look = Node::group(NodeId(1), vec![square(2, black()), square(3, black())]);
        let (hidden, none) = (HashSet::from([NodeId(3)]), HashSet::new());
        for (copies, want) in [(Some((&hidden, &none)), vec![2]), (None, vec![2, 3])] {
            let kept = waiting_look(&look, &square(4, black()), copies, (&HashMap::new(), &none), &Default::default(), &none);
            assert_eq!(kept.children().unwrap().iter().map(|n| n.id.0).collect::<Vec<_>>(), want);
        }
    }

    /// The look kept for a hidden group whose Transform makes a copy shows what it draws once the group is
    /// shown: the group and the copy in it, each in a group written as shown, have their hidden members
    /// shown. Without a copy, those members keep a state of their own.
    #[test]
    fn a_kept_look_of_a_hidden_group_shows_what_its_copies_hold() {
        // GUARDS: the kept look was not taken for one that a Transform's copies are grouped in.
        let hidden = |n: Node| Arc::new(Node { visible: false, ..n });
        let member = |id: u64| hidden(Node::clone(&square(id, Paint::solid(vectorcraft_color::Color::BLACK))));
        let copy = |id: u64| Arc::new(Node::group(NodeId(id), vec![member(id + 1)]));
        let look = hidden(Node::group(NodeId(1), vec![copy(10), copy(20)]));
        for copies in [1, 0] {
            let mut object = Node::clone(&hidden(Node::group(NodeId(2), vec![member(30)])));
            let params = serde_json::json!({ "moveH": 10.0, "copies": copies });
            object.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            let kept = waiting_look(&look, &object, None, (&HashMap::new(), &HashSet::new()), &Default::default(), &HashSet::new());
            let shown: Vec<(bool, bool)> = kept.children().unwrap().iter().map(|g| (g.visible, g.children().unwrap()[0].visible)).collect();
            assert_eq!(shown, [(true, copies > 0); 2], "{copies}: {kept:#?}");
        }
    }

    /// Looks in looks can grow by multiplication: each look here holds three objects that share mask art, the
    /// object of the look before it, so each has that look in it three times. What they hold is taken off the
    /// room before they are kept, and no more are kept once one doesn't fit. The three still share the art.
    #[test]
    fn looks_put_back_in_looks_stay_within_the_room_for_them() {
        const ROOM: usize = 2_000;
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let mut waiting = std::collections::BTreeMap::new();
        let (mut room, mut held, mut kept, none) = (ROOM, 0, vec![], HashSet::new());
        let mut inner = square(1, black());
        for id in (10..200).step_by(10) {
            let masked = |id: u64| {
                let mut n = Node::clone(&square(id, black()));
                let mask = vectorcraft_doc::OpacityMask { art: inner.clone(), clip: true, invert: false, disabled: false, linked: true };
                n.extras_mut().mask = Some(Box::new(mask));
                Arc::new(n)
            };
            let look = Node::group(NodeId(id), (1..4).map(|i| masked(id + i)).collect());
            let before = room;
            if !takes_room(&look, &waiting, &mut room, &none) {
                break;
            }
            let look = waiting_look(&look, &inner, None, (&HashMap::new(), &none), &waiting, &none);
            let mut objects = 0;
            vectorcraft_doc::swatches::walk_with_masks(&look, &mut |_| objects += 1);
            assert!(objects <= before - room, "{id}: {objects} objects took {}", before - room);
            let arts: Vec<_> = look.children().unwrap().iter().map(|c| Arc::as_ptr(&c.extras().mask.as_ref().unwrap().art)).collect();
            assert_eq!(arts, [arts[0]; 3], "{id}");
            held += objects;
            kept.push(objects);
            inner = square(id + 5, black());
            waiting.insert(inner.id, look);
        }
        // A look holds its group, the three objects and what each is masked by: a square, then the look before.
        assert_eq!(kept.get(..3), Some(&[7, 25, 79][..]), "{kept:?}");
        assert!(held <= ROOM && kept.len() < 7, "{kept:?}");
        assert_eq!(room, 0);
        assert!(!takes_room(&square(300, black()), &waiting, &mut room, &none));

        // The look of warped type stays as it was read, with the objects in it, when there is no room.
        let look = Node::group(NodeId(400), vec![inner.clone()]);
        let first = |look: &Node| look.children().unwrap()[0].id;
        assert_eq!(first(&with_looks_in_room(look.clone(), &waiting, &mut room, &none)), inner.id);
        let mut plenty = MAX_NODES;
        assert_eq!(first(&with_looks_in_room(look, &waiting, &mut plenty, &none)), waiting[&inner.id].id);
    }

    /// The look of an object is put back in a look only where another object can take its place. An object
    /// that clips its group or is a part of a compound path stays, in a mask of the look too, and nothing
    /// is taken off the room.
    #[test]
    fn looks_are_not_put_back_where_objects_clip_or_are_parts_of_a_compound_path() {
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let waiting = std::collections::BTreeMap::from([(NodeId(1), Node::group(NodeId(10), vec![square(11, black())]))]);
        let none = HashSet::new();
        let clipped = |ids: [u64; 2]| NodeKind::Group { children: ids.map(|id| square(id, black())).to_vec(), clip: true };
        let compound = NodeKind::Compound { children: vec![square(1, black()), square(2, black())], rule: FillRule::NonZero };
        for (what, kind, want, holds) in [
            ("clips", clipped([1, 2]), [1, 2], true),
            ("part of a compound path", compound, [1, 2], true),
            ("clipped", clipped([2, 1]), [2, 10], false),
        ] {
            for in_mask in [false, true] {
                let held = Arc::new(Node::new(NodeId(3), kind.clone()));
                let look = if in_mask {
                    let mut n = Node::clone(&square(4, black()));
                    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::clone(&held), true)));
                    Node::group(NodeId(5), vec![Arc::new(n)])
                } else {
                    Node::group(NodeId(5), vec![held])
                };
                let mut room = MAX_NODES;
                assert_eq!(takes_room(&look, &waiting, &mut room, &none), !holds, "{what}, {in_mask}");
                assert_eq!(room == MAX_NODES, holds, "{what}, {in_mask}");
                let back = with_looks_in_room(look, &waiting, &mut room, &none);
                let child = &back.children().unwrap()[0];
                let held = if in_mask { &child.extras().mask.as_ref().unwrap().art } else { child };
                let ids: Vec<u64> = held.children().unwrap().iter().map(|n| n.id.0).collect();
                assert_eq!(ids, want, "{what}, {in_mask}");
            }
        }

        // What an object that its own look replaces holds is gone with it, but for its mask.
        let clips = |id: u64| Node::new(NodeId(id), clipped([1, 2]));
        let mut masked = Node::clone(&square(6, black()));
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(clips(8), true)));
        let mut waiting = waiting;
        waiting.insert(NodeId(6), Node::group(NodeId(60), vec![square(61, black())]));
        for (n, takes) in [(clips(6), true), (masked, false)] {
            let look = Node::group(NodeId(5), vec![Arc::new(n)]);
            let mut room = MAX_NODES;
            assert_eq!(takes_room(&look, &waiting, &mut room, &none), takes, "{look:#?}");
        }
    }

    /// A character's pattern that the type's space can't place with finite numbers stays as it was
    /// read, and the others are still placed there.
    #[test]
    fn a_pattern_without_a_finite_place_in_the_type_stays_as_read() {
        let pattern = |xf: Affine| Paint::Pattern { pattern: "Dots".into(), xf };
        let (far, near) = (Affine::scale(1e10), Affine::translate((3.0, 4.0)));
        let style = vectorcraft_doc::CharStyle { fill: pattern(far), stroke: pattern(near), ..Default::default() };
        let mut runs = [vectorcraft_doc::TextRun::new("A", style)];
        let to_type = Affine::scale(1e300);
        place_character_patterns(&mut runs, to_type);
        assert_eq!(runs[0].style.fill, pattern(far));
        assert_eq!(runs[0].style.stroke, pattern(to_type * near));
    }

    /// A stroke with varying widths is weighed where the object's effects draw it, not where it would
    /// be without them, and not over a shadow's pixels.
    #[test]
    fn a_varied_stroke_is_weighed_under_the_effects_that_reshape_it() {
        let mut stroke = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 4.0);
        stroke.profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)] });
        let corners = serde_json::json!([[0.0, 0.0], [0.1, 0.0], [0.1, 0.1], [0.0, 0.1]]);
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let effects = vec![
            effect("distort.freeDistort", serde_json::json!({ "corners": corners })),
            effect("stylize.dropShadow", vectorcraft_effects::default_params("stylize.dropShadow").unwrap()),
        ];
        let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() };
        let varied = varied_stroke(&square(1, Paint::None), &appearance).expect("its widths show");
        for n in [&varied.with, &varied.without] {
            let ids: Vec<&str> = n.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!(ids, ["distort.freeDistort"]);
        }
        // Without it, the stroke is there unseen, so that an effect that outlines it draws the same.
        let shows = |n: &Node| n.appearance.items.iter().map(|i| i.opacity()).collect::<Vec<_>>();
        assert_eq!((shows(&varied.with), shows(&varied.without)), (vec![0.5], vec![0.0]));
    }

    /// A lone anchor, which a fill does not paint, does not move what the fill paints when the
    /// arrowheads are placed against the drawn look: a filled line with a head and a stray anchor
    /// well outside it still fits a look of the line and its head alone.
    #[test]
    fn a_lone_anchor_does_not_move_the_painted_box_heads_are_placed_by() {
        use craft_geom::{Point, SubPath};
        use vectorcraft_doc::{ArrowAlign, Arrowhead, CustomArrowhead, FillLayer, StrokeLayer};
        let wedge = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        let mut stroke = StrokeLayer::new(Paint::solid(vectorcraft_doc::color::Color::BLACK), 2.0);
        stroke.end_arrow = Some(Arrowhead::Custom(Arc::new(CustomArrowhead::new("Wedge".into(), wedge))));
        stroke.arrow_align = ArrowAlign::Tip;
        let mut appearance = Appearance::default();
        appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(vectorcraft_doc::color::Color::BLACK))));
        appearance.items.push(AppearanceItem::Stroke(stroke));
        let line = SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(100.0, 50.0)], false);
        let plain = Node::path(NodeId(1), PathData::single(line.clone()), appearance.clone());
        let want = painted_bounds(&plain, &appearance).unwrap();
        let look =
            Node::path(NodeId(2), shapes::rectangle(want), Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0));
        let stray = SubPath::new(vec![craft_geom::Anchor::corner(Point::new(50.0, 200.0))], false);
        let object = Node::path(NodeId(3), PathData::new(vec![line, stray]), appearance.clone());
        let checks = &mut OutlineChecks::new();
        let placed = heads_placed(&object, &look, appearance, Affine::IDENTITY, checks).expect("the heads fit the look");
        assert!(placed.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.arrow_align == ArrowAlign::Tip)));
    }

    /// The paint of a group follows its members at 0% opacity, whose own paint doesn't show: arrowheads fit a look that
    /// the group paints around such a member. They don't fit one without paint on the group or with a hidden member.
    #[test]
    fn heads_fit_what_a_group_paints_around_a_member_at_no_opacity() {
        use craft_geom::{Point, SubPath};
        let black = || Paint::solid(vectorcraft_doc::color::Color::BLACK);
        let wedge = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        let mut stroke = StrokeLayer::new(black(), 2.0);
        stroke.end_arrow = Some(Arrowhead::Custom(Arc::new(CustomArrowhead::new("Wedge".into(), wedge))));
        stroke.arrow_align = ArrowAlign::Tip;
        let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(100.0, 50.0)], false));
        let object = Node::path(NodeId(1), line, appearance.clone());
        let drawn = painted_bounds(&object, &appearance).expect("the line and its head are drawn");
        // The stroke of the group is 2 points wide. That of the member reaches farther and doesn't show.
        let member = |opacity| {
            let own = Appearance::basic(black(), black(), 30.0);
            Node { opacity, ..Node::path(NodeId(2), shapes::rectangle(drawn.inflate(-1.0, -1.0)), own) }
        };
        let painted = |children: Vec<Node>, paint: Paint| {
            let mut group = Node::group(NodeId(3), children.into_iter().map(Arc::new).collect());
            group.appearance = Appearance::basic(Paint::None, paint, 2.0).into();
            group
        };
        let nested = |opacity, inner| Node { opacity, ..Node::group(NodeId(4), vec![Arc::new(member(inner))]) };
        // The paint of a group doesn't cover an instance, here one below the line.
        let placed = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((50.0, 300.0)) };
        let instance = Node { opacity: 0.0, ..Node::new(NodeId(5), placed) };
        // Art that shows, with a member at 0% far below it that the group's stroke doesn't paint.
        let shows = Node::path(NodeId(6), shapes::rectangle(drawn), Appearance::basic(black(), Paint::None, 0.0));
        let far = Node { opacity: 0.0, ..Node::path(NodeId(7), shapes::rectangle(drawn + Vec2::new(0.0, 300.0)), Appearance::default()) };
        let mut weightless = painted(vec![shows.clone(), far], black());
        weightless.appearance = Appearance::basic(Paint::None, black(), 0.0).into();
        // A fill doesn't paint a slanted line.
        let with_line = |paint: Appearance| {
            let slanted = PathData::single(SubPath::polyline(&[Point::new(0.0, 300.0), Point::new(90.0, 360.0)], false));
            let line = Node { opacity: 0.0, ..Node::path(NodeId(8), slanted, Appearance::default()) };
            let mut group = painted(vec![shows.clone(), line], black());
            group.appearance = paint.into();
            group
        };
        for (what, look, fits) in [
            ("a member at 0%", painted(vec![member(0.0)], black()), true),
            ("a member of a group at 0%", painted(vec![nested(0.0, 1.0)], black()), true),
            ("a member at 0% of a group that shows", painted(vec![nested(1.0, 0.0)], black()), true),
            ("a symbol instance at 0% beside it", painted(vec![member(0.0), instance], black()), true),
            ("a stroke of no weight", weightless, true),
            ("a fill around a line far below", with_line(Appearance::basic(black(), Paint::None, 0.0)), true),
            ("a stroke around a line far below", with_line(Appearance::basic(Paint::None, black(), 1.0)), false),
            ("a group without paint", painted(vec![member(0.0)], Paint::None), false),
            ("a hidden member", painted(vec![Node { visible: false, ..member(0.0) }], black()), false),
        ] {
            let placed = heads_placed(&object, &look, appearance.clone(), Affine::IDENTITY, &mut OutlineChecks::new());
            let at_tip = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.arrow_align == ArrowAlign::Tip);
            let tips = placed.map(|a| a.items.iter().filter(|i| at_tip(i)).count());
            assert_eq!(tips, fits.then_some(1), "{what}");
        }
    }

    /// Art at 0% opacity is left out of the art that shows, but not out of a group that clips, whose objects shape it.
    #[test]
    fn art_that_shows_keeps_the_objects_of_a_group_that_clips() {
        let square = |id, opacity| {
            let fill = Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
            Arc::new(Node { opacity, ..Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), fill) })
        };
        let mut pieces = Node::group(NodeId(1), vec![square(2, 0.0)]);
        pieces.set_clipping_path(true);
        let clipped = |rest: Vec<Arc<Node>>| {
            let children = std::iter::once(Arc::new(pieces.clone())).chain(rest).collect();
            Node::new(NodeId(3), NodeKind::Group { children, clip: true })
        };
        let plain = Node::group(NodeId(4), vec![square(5, 0.0), square(6, 1.0)]);
        let shown = shown_art(&clipped(vec![Arc::new(plain)]));
        assert_eq!(shown, clipped(vec![Arc::new(Node::group(NodeId(4), vec![square(6, 1.0)]))]));
    }

    /// Where the drawn look's bounds fit both placements of a head, one is taken only when the head moves too little
    /// between them to tell, also on a copy that the effect gives wider strokes.
    #[test]
    fn a_heads_move_on_a_wider_copy_keeps_its_placement_open() {
        use craft_geom::{Point, SubPath};
        use vectorcraft_doc::{Arrowhead, CustomArrowhead, StrokeLayer};
        let black = || Paint::solid(vectorcraft_doc::color::Color::BLACK);
        let wedge = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        // The path ends inside its own bounds.
        let points = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0), (0.0, 50.0), (50.0, 50.0)].map(Point::from);
        let spiral = PathData::single(SubPath::polyline(&points, false));
        for (scale, placed) in [(150.0, true), (2000.0, false)] {
            // The head moves 0.1 pt on the path itself.
            let mut stroke = StrokeLayer::new(black(), 2.0);
            stroke.end_arrow = Some(Arrowhead::Custom(Arc::new(CustomArrowhead::new("Wedge".into(), wedge.clone()).with_stop(0.05))));
            let params = serde_json::json!({ "scaleH": scale, "scaleV": scale, "copies": 1, "strokes": true });
            let effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
            let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() };
            let object = Node::path(NodeId(3), spiral.clone(), appearance.clone());
            let places = turned_places(&object, &appearance, &mut OutlineChecks::new()).expect("within the limits");
            assert_eq!(places.len(), 2, "{scale}");
            let drawn = placed_bounds(&object, &appearance, &places).expect("both are drawn");
            let look = Node::path(NodeId(2), shapes::rectangle(drawn), Appearance::basic(black(), Paint::None, 0.0));
            let got = heads_placed(&object, &look, appearance, Affine::IDENTITY, &mut OutlineChecks::new());
            assert_eq!(got.is_some(), placed, "{scale}");
        }
    }

    /// Copies that a Transform scales, rotates or reflects are measured where they are drawn, their
    /// strokes scaled when the effect scales them, and what that takes comes from the import's limit, up
    /// to the limit for one object: with one line too few left, copies past counting or more work than
    /// one object may take, the arrowheads aren't placed.
    #[test]
    fn arrowheads_on_turned_copies_are_placed_within_the_limit() {
        use craft_geom::{Point, SubPath};
        use vectorcraft_doc::{ArrowAlign, Arrowhead, CustomArrowhead, StrokeLayer};
        let wedge = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(3.0, 2.0), Point::new(3.0, -1.0)], true));
        let line = PathData::single(SubPath::polyline(&[Point::new(0.0, 50.0), Point::new(100.0, 50.0)], false));
        let arrowed = |copies: u64, scaled: bool| {
            let mut stroke = StrokeLayer::new(Paint::solid(vectorcraft_doc::color::Color::BLACK), 2.0);
            stroke.end_arrow = Some(Arrowhead::Custom(Arc::new(CustomArrowhead::new("Wedge".into(), wedge.clone()).with_stop(2.0))));
            stroke.arrow_align = ArrowAlign::Tip;
            let params = serde_json::json!({ "scaleH": 200.0, "scaleV": 200.0, "moveV": 40.0, "copies": copies, "strokes": scaled });
            let effects = vec![Effect { id: "distort.transform".into(), params, visible: true }];
            Appearance { items: vec![AppearanceItem::Stroke(stroke)], effects, ..Appearance::default() }
        };
        let look_of_copy = |scaled: bool| {
            let plain = Appearance { effects: vec![], ..arrowed(1, scaled) };
            let mut larger = plain.clone();
            larger.scale_strokes(if scaled { 2.0 } else { 1.0 });
            // About the center of the line, then 40 pt down.
            let copy = PathData::single(SubPath::polyline(&[Point::new(-50.0, 90.0), Point::new(150.0, 90.0)], false));
            let first = path_painted_bounds(&line, FillRule::NonZero, &plain).unwrap();
            let both = first.union(path_painted_bounds(&copy, FillRule::NonZero, &larger).unwrap());
            let black = Paint::solid(vectorcraft_doc::color::Color::BLACK);
            Node::path(NodeId(2), shapes::rectangle(both), Appearance::basic(black, Paint::None, 0.0))
        };
        let object = |appearance: &Appearance| Node::path(NodeId(3), line.clone(), appearance.clone());
        for scaled in [false, true] {
            let appearance = arrowed(1, scaled);
            let object = object(&appearance);
            let needed = {
                let mut checks = OutlineChecks::new();
                let all = checks.left.lines;
                let placed = heads_placed(&object, &look_of_copy(scaled), appearance.clone(), Affine::IDENTITY, &mut checks);
                let placed = placed.expect("the copy is measured where it is");
                assert!(!placed.items.is_empty(), "{scaled}");
                assert!(placed.items.iter().all(|i| matches!(i, AppearanceItem::Stroke(s) if s.arrow_align == ArrowAlign::Tip)), "{scaled}");
                all - checks.left.lines
            };
            assert!(needed > 0, "{scaled}");
            for (lines, fits) in [(needed, true), (needed - 1, false)] {
                let mut checks = OutlineChecks { left: OutlineWork { lines, pairs: 0 }, ..OutlineChecks::default() };
                let placed = heads_placed(&object, &look_of_copy(scaled), appearance.clone(), Affine::IDENTITY, &mut checks);
                assert_eq!((placed.is_some(), checks.left.lines == 0), (fits, fits), "{scaled}, {lines} left");
            }
            assert!(heads_placed(&object, &look_of_copy(!scaled), appearance, Affine::IDENTITY, &mut OutlineChecks::new()).is_none(), "{scaled}");
        }
        // The centered copy fits inside the original's painted bounds.
        let mut smaller = arrowed(1, true);
        smaller.effects[0].params["scaleH"] = serde_json::json!(50.0);
        smaller.effects[0].params["scaleV"] = serde_json::json!(50.0);
        smaller.effects[0].params["moveV"] = serde_json::json!(0.0);
        let bounds = path_painted_bounds(&line, FillRule::NonZero, &smaller).unwrap();
        let black = Paint::solid(vectorcraft_doc::color::Color::BLACK);
        let look = Node::path(NodeId(2), shapes::rectangle(bounds), Appearance::basic(black, Paint::None, 0.0));
        let centered = object(&smaller);
        assert!(heads_placed(&centered, &look, smaller.clone(), Affine::IDENTITY, &mut OutlineChecks::new()).is_some());
        let mut checks = OutlineChecks { left: OutlineWork { lines: 0, pairs: 0 }, ..OutlineChecks::default() };
        assert!(heads_placed(&centered, &look, smaller, Affine::IDENTITY, &mut checks).is_none());

        // A stroke that doesn't show takes nothing from the limit, however many anchors its head has, and its head is
        // placed nowhere.
        let most = CustomArrowhead::MAX_ANCHORS;
        let zigzag: Vec<Point> = (0..most).map(|i| Point::new(if i % 2 == 0 { 0.0 } else { 3.0 }, 1.0)).collect();
        let dense = Arrowhead::Custom(Arc::new(CustomArrowhead::new("Dense".into(), PathData::single(SubPath::polyline(&zigzag, true)))));
        for (visible, opacity) in [(false, 1.0), (true, 0.0)] {
            let mut beside = arrowed(1, true);
            let unseen = StrokeLayer { end_arrow: Some(dense.clone()), visible, opacity, ..beside.stroke().unwrap().clone() };
            beside.items.extend(vec![AppearanceItem::Stroke(unseen); MAX_OUTLINE_LINES / most + 1]);
            let placed = heads_placed(&object(&beside), &look_of_copy(true), beside, Affine::IDENTITY, &mut OutlineChecks::new());
            assert!(placed.is_some(), "visible: {visible}, opacity {opacity}");
        }
        // Art of the drawn look that doesn't show, far from the rest, doesn't count either. The same art does when it shows.
        let black = || Paint::solid(vectorcraft_doc::color::Color::BLACK);
        let far = Node::path(NodeId(4), shapes::rectangle(Rect::new(900.0, 0.0, 950.0, 50.0)), Appearance::basic(black(), Paint::None, 0.0));
        for (visible, opacity, fits) in [(false, 1.0, true), (true, 0.0, true), (true, 1.0, false)] {
            let beside = Node { visible, opacity, ..far.clone() };
            let look = Node::group(NodeId(5), vec![Arc::new(look_of_copy(true)), Arc::new(beside)]);
            let plain = arrowed(1, true);
            let placed = heads_placed(&object(&plain), &look, plain, Affine::IDENTITY, &mut OutlineChecks::new());
            assert_eq!(placed.is_some(), fits, "visible: {visible}, opacity {opacity}");
        }

        let mut many = arrowed(1000, false);
        many.effects = vec![many.effects[0].clone(); 7];
        let mut checks = OutlineChecks::new();
        let all = checks.left.lines;
        assert!(turned_places(&object(&many), &many, &mut checks).is_none());
        assert_eq!(checks.left.lines, all, "no place is worked out");
        // A copy ten times as long has ten times the dashes along it, unless they are as much longer.
        let dashed = |copies: u64, scaled: bool| {
            let mut appearance = arrowed(copies, scaled);
            appearance.effects[0].params["scaleH"] = serde_json::json!(1000.0);
            appearance.effects[0].params["scaleV"] = serde_json::json!(1000.0);
            if let AppearanceItem::Stroke(s) = &mut appearance.items[0] {
                s.dash = Some(Dash { pattern: vec![1.0, 1.0], offset: 0.0, align_corners: false });
            }
            let mut checks = OutlineChecks::new();
            let places = turned_places(&object(&appearance), &appearance, &mut checks).map(|p| p.len());
            (places, all - checks.left.lines)
        };
        let ((places, more), (scaled_places, fewer)) = (dashed(1, false), dashed(1, true));
        assert_eq!((places, scaled_places), (Some(2), Some(2)));
        assert!(more > fewer + 1000, "{more} and {fewer} spent");
        // The third copy is a thousand times as long: one object doesn't take the limit of the others.
        let (places, spent) = dashed(3, false);
        assert_eq!(places, None);
        assert!(spent > more && spent <= MAX_OUTLINE_LINES, "{spent} spent");
    }

    /// The outline check works from one budget for the object: a look of the outline drawn twice
    /// (a fill and a stroke) matches, one drawn thousands of times gives up and keeps the drawn
    /// look instead of comparing every copy, having worked out no more distances than the budget
    /// holds.
    #[test]
    fn the_outline_check_has_one_budget_for_the_object() {
        let zig = vectorcraft_doc::Effect {
            id: "distort.zigZag".into(),
            params: serde_json::json!({"size": 3.0, "relative": false, "ridges": 4, "points": "corner"}),
            visible: true,
        };
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0));
        let appearance = Appearance { effects: vec![zig.clone()], ..Appearance::basic(Paint::None, Paint::None, 0.0) };
        let object = Node::path(NodeId(1), path.clone(), appearance.clone());
        let outline = vectorcraft_effects::apply_geometry(std::slice::from_ref(&zig), &path, Rect::new(0.0, 0.0, 100.0, 60.0));
        let look = |copies: u64| {
            let drawn = (0..copies).map(|i| Arc::new(Node::path(NodeId(10 + i), outline.clone(), Appearance::default()))).collect();
            Node::group(NodeId(2), drawn)
        };
        // Whether the object draws `look`, and how many distances the check worked out.
        let check = |look: &Node| {
            let before = OUTLINE_PAIRS.get();
            let drawn = draws_look_outline(&object, &appearance, look, &mut OutlineChecks::new());
            (drawn, OUTLINE_PAIRS.get() - before)
        };
        let (drawn, two) = check(&look(2));
        assert!(drawn);
        let (drawn, many) = check(&look(5_000));
        assert!(many <= u64::try_from(MAX_OUTLINE_PAIRS).unwrap(), "5,000 copies: {many} distances; 2 copies: {two}");
        assert!(!drawn);
    }

    /// A look that draws nothing stands for a path or a compound path only when that paints nothing.
    #[test]
    fn an_empty_look_is_not_the_outline_of_a_path_that_paints() {
        let bloat = vectorcraft_doc::Effect { id: "distort.puckerBloat".into(), params: serde_json::json!({"amount": -50.0}), visible: true };
        let blue = Paint::solid(vectorcraft_doc::color::Color::rgb(0.0, 0.0, 1.0));
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 60.0));
        let empty = Node::group(NodeId(9), vec![]);
        for (paint, stands) in [(blue, false), (Paint::None, true)] {
            let appearance = Appearance { effects: vec![bloat.clone()], ..Appearance::basic(paint, Paint::None, 0.0) };
            let path = Node::path(NodeId(1), square.clone(), appearance.clone());
            let kind = NodeKind::Compound { children: vec![Arc::new(path.clone())], rule: FillRule::NonZero };
            let compound = Node::new(NodeId(2), kind);
            for object in [path, compound] {
                assert_eq!(draws_look_outline(&object, &appearance, &empty, &mut OutlineChecks::new()), stands);
            }
        }
    }

    /// A group's members and its look share one number of flattened segments: a group of many large
    /// circles stops at it, one with more members than it holds is given up before its effects run
    /// or anything is flattened, and a group of two circles is compared.
    #[test]
    fn the_outline_check_has_one_number_of_segments_for_a_groups_members() {
        let bloat = vectorcraft_doc::Effect { id: "distort.puckerBloat".into(), params: serde_json::json!({"amount": 20.0}), visible: true };
        let appearance = Appearance { effects: vec![bloat], ..Appearance::default() };
        let black = || Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        // Whether a group of `count` ellipses `size` wide is drawn as its look, and how many
        // segments the check kept.
        let check = |count: u64, size: f64| {
            let circle = shapes::ellipse(Rect::new(0.0, 0.0, size, size));
            let members = (0..count).map(|i| Arc::new(Node::path(NodeId(10 + i), circle.clone(), black()))).collect();
            let object = Node::group(NodeId(1), members);
            // Every member draws the same outline.
            let bounds = circle.bounds().unwrap();
            let drawn = vectorcraft_effects::apply_geometry(&appearance.effects, &circle, bounds);
            let look = Node::group(NodeId(2), vec![Arc::new(Node::path(NodeId(3), drawn, black()))]);
            let before = OUTLINE_LINES.get();
            let drawn = draws_look_outline(&object, &appearance, &look, &mut OutlineChecks::new());
            (drawn, OUTLINE_LINES.get() - before)
        };
        let (drawn, two) = check(2, 1000.0);
        assert!(drawn && two > 300, "two circles: {two} segments");
        // Without the shared number each circle would keep its own: far more than it holds.
        let many = u64::try_from(2 * MAX_OUTLINE_LINES / (two / 3)).unwrap();
        let (drawn, kept) = check(many, 1000.0);
        assert!(!drawn, "{many} circles");
        assert!((MAX_OUTLINE_LINES / 2..=MAX_OUTLINE_LINES + 1).contains(&kept), "{many} circles: {kept} segments");
        let over = u64::try_from(MAX_OUTLINE_LINES / 5 + 1).unwrap();
        assert_eq!(check(over, 1000.0), (false, 0), "{over} circles, each an object of four segments");
    }

    /// The outline check reshapes the object as it is drawn, its effects working from its bounds
    /// with its lone anchors: a 10 pt line with a lone anchor at (100, 50), scaled 200% about
    /// (50, 25), matches a look of that line drawn from (-50, -25), and not one of the line scaled
    /// about its own center.
    #[test]
    fn the_outline_check_reshapes_from_bounds_with_lone_anchors() {
        use craft_geom::{Point, SubPath};
        let scale =
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200, "scaleV": 200}), visible: true };
        let path = PathData::new(vec![
            SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0)], false),
            SubPath::polyline(&[Point::new(100.0, 50.0)], false),
        ]);
        let appearance = Appearance { effects: vec![scale], ..Appearance::basic(Paint::None, Paint::None, 0.0) };
        let object = Node::path(NodeId(1), path, appearance.clone());
        let look = |from: Point, to: Point| {
            let drawn = PathData::single(SubPath::polyline(&[from, to], false));
            Node::group(NodeId(2), vec![Arc::new(Node::path(NodeId(3), drawn, Appearance::default()))])
        };
        let checks = &mut OutlineChecks::new();
        assert!(draws_look_outline(&object, &appearance, &look(Point::new(-50.0, -25.0), Point::new(-30.0, -25.0)), checks));
        assert!(!draws_look_outline(&object, &appearance, &look(Point::new(-5.0, 0.0), Point::new(15.0, 0.0)), checks));
    }

    /// The outline check holds for every point of the outlines, not only the points it checks: a
    /// 0.25 pt line whose look has only short pieces over its ends, 0.24 pt away, leaves the
    /// line's middle about 0.27 pt from the look, so the drawn look stays. The line drawn 0.1 pt
    /// away matches.
    #[test]
    fn the_outline_check_holds_between_the_points_it_checks() {
        use craft_geom::{PathData, SubPath};
        use kurbo::Point;
        let appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        let line = PathData::new(vec![SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(0.25, 0.0)], false)]);
        let object = Node::path(NodeId(1), line, appearance.clone());
        let look = |pieces: &[[Point; 2]]| {
            let drawn = PathData::new(pieces.iter().map(|p| SubPath::polyline(p, false)).collect());
            Node::group(NodeId(2), vec![Arc::new(Node::path(NodeId(3), drawn, Appearance::default()))])
        };
        let ends = [[Point::new(0.0, 0.24), Point::new(0.01, 0.24)], [Point::new(0.24, 0.24), Point::new(0.25, 0.24)]];
        let checks = &mut OutlineChecks::new();
        assert!(!draws_look_outline(&object, &appearance, &look(&ends), checks));
        assert!(draws_look_outline(&object, &appearance, &look(&[[Point::new(0.0, 0.1), Point::new(0.25, 0.1)]]), checks));
    }

    /// Outlines are matched path for path. A look with a group's two nested squares in one compound
    /// path has a hole in place of the inner one, so it isn't the group's look, though its outlines
    /// are the same. The two as separate paths are.
    #[test]
    fn a_compound_path_is_not_the_look_of_a_groups_separate_paths() {
        let black = || Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        let square = |id: u64, from: f64, to: f64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(from, from, to, to)), black()));
        let squares = [square(2, 0.0, 40.0), square(3, 10.0, 30.0)];
        let object = Node::group(NodeId(1), squares.to_vec());
        let effects = vec![zig_zag(1)];
        let look = look_of(&object, &effects);
        let appearance = Appearance { effects, ..Appearance::default() };
        let mut ring = Node::new(NodeId(98), NodeKind::Compound { children: look.children().unwrap().to_vec(), rule: FillRule::EvenOdd });
        ring.appearance = black().into();
        let ring = Node::group(NodeId(99), vec![Arc::new(ring)]);
        let checks = &mut OutlineChecks::new();
        assert!(draws_look_outline(&object, &appearance, &look, checks), "separate paths");
        assert!(!draws_look_outline(&object, &appearance, &ring, checks), "a compound path");
    }

    /// Effect `id` with `params`, shown.
    fn effect(id: &str, params: serde_json::Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    /// A black line from (`x0`, 0) to (`x1`, 0) with `effects`.
    fn line(id: u64, x0: f64, x1: f64, effects: Vec<Effect>) -> Node {
        use craft_geom::{Point, SubPath};
        let black = Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        let path = PathData::single(SubPath::polyline(&[Point::new(x0, 0.0), Point::new(x1, 0.0)], false));
        Node::path(NodeId(id), path, Appearance { effects, ..black })
    }

    /// A Zig Zag of 3 pt with `ridges` ridges and corner points.
    fn zig_zag(ridges: u32) -> Effect {
        effect("distort.zigZag", serde_json::json!({"size": 3.0, "relative": false, "ridges": ridges, "points": "corner"}))
    }

    /// What `object` with `effects` draws, as its drawn look.
    fn look_of(object: &Node, effects: &[Effect]) -> Node {
        let appearance = Appearance { effects: effects.to_vec(), ..(*object.appearance).clone() };
        let (outlines, _) = live_outlines(object, &appearance, Knockout::Neutral, &mut HashMap::new()).expect("it draws outlines");
        let black = || Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        let drawn = (100..).zip(outlines.paths).map(|(id, (path, _))| Arc::new(Node::path(NodeId(id), path, black()))).collect();
        Node::group(NodeId(99), drawn)
    }

    /// A path and a group with Zig Zag, and a path with Pucker & Bloat, take their work from the
    /// file's one total: each is read where exactly what it needs is left, and keeps its drawn look
    /// where one segment or one distance less is.
    #[test]
    fn the_outline_checks_of_a_file_have_one_total() {
        let cases = [
            (line(1, 0.0, 40.0, vec![]), zig_zag(3)),
            (Node::group(NodeId(1), vec![Arc::new(line(2, 0.0, 40.0, vec![])), Arc::new(line(3, 50.0, 70.0, vec![]))]), zig_zag(3)),
            (line(1, 0.0, 40.0, vec![]), effect("distort.puckerBloat", serde_json::json!({"amount": 20.0}))),
        ];
        for (object, effect) in cases {
            let appearance = Appearance { effects: vec![effect.clone()], ..(*object.appearance).clone() };
            let look = look_of(&object, std::slice::from_ref(&effect));
            let check = |left: OutlineWork| {
                let mut checks = OutlineChecks { left, ..OutlineChecks::default() };
                (draws_look_outline(&object, &appearance, &look, &mut checks), checks.left)
            };
            let all = OutlineChecks::new().left;
            let (read, left) = check(all);
            assert!(read, "{}", effect.id);
            let needs = OutlineWork { lines: all.lines - left.lines, pairs: all.pairs - left.pairs };
            assert!(needs.lines > 0 && needs.pairs > 0, "{}: {needs:?}", effect.id);
            assert_eq!(check(needs), (true, OutlineWork::default()), "{}", effect.id);
            assert!(!check(OutlineWork { lines: needs.lines - 1, ..needs }).0, "{}: one segment less", effect.id);
            assert!(!check(OutlineWork { pairs: needs.pairs - 1, ..needs }).0, "{}: one distance less", effect.id);
        }
    }

    /// The segments that Zig Zag makes are counted before it runs: a path whose ridges, or whose
    /// members' and group's ridges together, would pass one object's limit is given up having spent
    /// what looking at it took. A member's Twist counts the pieces it splits the member into, and a
    /// Convert to Shape counts its shape, however many segments the path has. An object with an
    /// effect whose result isn't counted is checked only while all that one object may spend is
    /// left. Each spends what its outlines came to.
    #[test]
    fn the_outline_check_counts_what_an_effect_makes_before_it_runs() {
        let check_with = |lines: usize, object: &Node, effects: Vec<Effect>| {
            let appearance = Appearance { effects, ..(*object.appearance).clone() };
            let mut checks = OutlineChecks { left: OutlineWork { lines, pairs: MAX_FILE_OUTLINE_PAIRS }, ..OutlineChecks::default() };
            let made = OUTLINE_LINES.get();
            let read = draws_look_outline(object, &appearance, &Node::group(NodeId(99), vec![]), &mut checks);
            (read, lines - checks.left.lines, OUTLINE_LINES.get() - made)
        };
        let check = |object: &Node, effects: Vec<Effect>| check_with(MAX_FILE_OUTLINE_LINES, object, effects);
        let lines =
            |count: u64, ridges: u32| Node::group(NodeId(1), (0..count).map(|i| Arc::new(line(10 + i, 0.0, 40.0, vec![zig_zag(ridges)]))).collect());
        // Nine members of 101 × 101 segments pass 90,000 of 100,000; ten pass it all, on the tenth.
        assert_eq!(check(&lines(10, 100), vec![zig_zag(100)]), (false, 1 + 10 * 2, 0));
        let (read, spent, made) = check(&lines(9, 100), vec![zig_zag(100)]);
        assert!(!read && spent > 9 * 101 * 101 && made > 0, "{spent} spent, {made} made");
        // Twist splits a line into 16 pieces: 16 × 101 segments and 1 for each member, so 61 members
        // fit and the 62nd doesn't.
        let twist = effect("distort.twist", serde_json::json!({"angle": 45.0}));
        let twisted = |count: u64| Node::group(NodeId(1), (0..count).map(|i| Arc::new(line(10 + i, 0.0, 40.0, vec![twist.clone()]))).collect());
        assert_eq!(check(&twisted(62), vec![zig_zag(100)]), (false, 1 + 62 * 3, 0));
        let (read, spent, made) = check(&twisted(61), vec![zig_zag(100)]);
        assert!(!read && spent > 61 * 101 && made > 0, "{spent} spent, {made} made");
        // 2,000 short segments, each one piece: at 64 pieces each they would pass the limit.
        let steps = craft_geom::SubPath::polyline(&(0..=2000).map(|i| craft_geom::Point::new(f64::from(i) * 0.02, 0.0)).collect::<Vec<_>>(), false);
        let mut fine = line(2, 0.0, 40.0, vec![twist.clone()]);
        fine.kind = NodeKind::Path { path: PathData::single(steps), rule: FillRule::NonZero, live: None, clipping: false, guide: false };
        let (read, _, made) = check(&Node::group(NodeId(1), vec![Arc::new(fine.clone())]), vec![zig_zag(4)]);
        assert!(!read && made > 0, "a member of 2,000 segments with a Twist: {made} made");
        // A rectangle around them has four segments, and Zig Zag makes 404 of those.
        fine.appearance = line(2, 0.0, 40.0, vec![]).appearance.clone();
        let rectangle = effect("convertToShape.rectangle", serde_json::json!({}));
        let (read, spent, made) = check(&fine, vec![rectangle, zig_zag(100)]);
        assert!(!read && made > 0 && spent < 2000, "a rectangle around 2,000 segments: {spent} spent, {made} made");
        // What the effects before a rectangle make is spent though the rectangle replaces it: 101 ×
        // 101 segments of a line, and 101 of each of a rectangle's 8 before a second one. With three
        // such effects before it that would pass the limit, and nothing runs.
        let rectangle = || effect("convertToShape.rectangle", serde_json::json!({}));
        let single = line(1, 0.0, 40.0, vec![]);
        let (read, spent, made) = check(&single, vec![zig_zag(100), zig_zag(100), rectangle()]);
        assert!(!read && made > 0 && (101 * 101..101 * 101 + 100).contains(&spent), "{spent} spent, {made} made");
        let (_, twice, _) = check(&single, vec![zig_zag(100), zig_zag(100), rectangle(), zig_zag(100), rectangle()]);
        assert_eq!(twice, spent + 8 * 101);
        assert_eq!(check(&single, vec![zig_zag(100), zig_zag(100), zig_zag(100), rectangle()]), (false, 2, 0));
        // So is what a member's Twist and the group's Zig Zag make of it: 16 × 101 for each member.
        let twist_first = effect("distort.twist", serde_json::json!({"angle": 45.0}));
        let two = (0..2).map(|i| Arc::new(line(10 + i, 0.0, 40.0, vec![twist_first.clone()]))).collect();
        let (read, spent, _) = check(&Node::group(NodeId(1), two), vec![zig_zag(100), rectangle()]);
        assert!(!read && (2 * 16 * 101..2 * 16 * 101 + 100).contains(&spent), "{spent} spent");
        // And one object's worth where a rectangle replaces what an effect that isn't counted made.
        let grown = effect("path.offsetPath", serde_json::json!({"offset": 2.0}));
        let (read, spent, _) = check(&single, vec![grown, rectangle()]);
        assert!(!read && (MAX_OUTLINE_LINES..MAX_OUTLINE_LINES + 100).contains(&spent), "{spent} spent");
        // What the effects made is spent, not the most they could: Twist after Zig Zag counts as 64
        // pieces of each of 101 short segments until it has run.
        let (read, spent, made) = check(&line(1, 0.0, 40.0, vec![]), vec![zig_zag(100), twist]);
        assert!(!read && made > 0 && spent < 101 * 64, "{spent} spent, {made} made");
        // An effect whose result isn't counted runs where a whole object's worth is left past the
        // object, the 2 segments Zig Zag makes and its look, 4 in all.
        let offset = effect("path.offsetPath", serde_json::json!({"offset": 2.0}));
        let object = line(1, 0.0, 40.0, vec![]);
        assert_eq!(check_with(MAX_OUTLINE_LINES + 3, &object, vec![zig_zag(1), offset.clone()]), (false, 4, 0));
        let (read, spent, made) = check_with(MAX_OUTLINE_LINES + 4, &object, vec![zig_zag(1), offset.clone()]);
        assert!(!read && made > 0 && spent < MAX_OUTLINE_LINES / 10, "{spent} spent, {made} made");
        // The ridges before it still count.
        assert_eq!(check(&object, vec![zig_zag(100), zig_zag(100), zig_zag(100), offset]), (false, 2, 0));
        // Pathfinder effects make pieces where members cross.
        let (makes, known) = Makes::of(&[effect("pathfinder.divide", serde_json::json!({})), zig_zag(1)]);
        assert_eq!((makes.times, known), (2, false));
    }

    /// Numbers that a document stores as text count as the effect draws them.
    #[test]
    fn numbers_stored_as_text_count_in_what_effects_make() {
        let ridges = |ridges: serde_json::Value| Makes::of(&[effect("distort.zigZag", serde_json::json!({ "ridges": ridges }))]).0.times;
        assert_eq!([ridges(serde_json::json!(7)), ridges(serde_json::json!("7"))], [8, 8]);
        let split = |angle: &str| Makes::of(&[effect("distort.twist", serde_json::json!({ "angle": angle }))]).0.split.unwrap();
        assert_eq!(split("10"), 16.0);
        assert!((split("360 deg") - (2.0 + 4.0 * std::f64::consts::TAU)).abs() < 1e-9);
        for (amount, moves) in [("0 %", false), ("20 %", true)] {
            assert_eq!(puckers_outline(&[effect("distort.puckerBloat", serde_json::json!({ "amount": amount }))]), moves, "{amount}");
        }
    }

    /// A group is checked with what the checks inside it worked out: each level of three nested Zig
    /// Zags costs the segments its own effect makes, and a look that isn't the outer effect's isn't
    /// taken.
    #[test]
    fn nested_groups_take_the_outlines_already_worked_out() {
        let mut checks = OutlineChecks::new();
        let mut object = line(1, 0.0, 40.0, vec![]);
        for level in 1..=3u32 {
            let effects = vec![zig_zag(1)];
            let look = look_of(&object, &effects);
            let appearance = Appearance { effects, ..(*object.appearance).clone() };
            let before = checks.left.lines;
            assert!(draws_look_outline(&object, &appearance, &look, &mut checks), "level {level}");
            assert_eq!(checks.drawn.len(), 1, "level {level}: the art of the object checked last alone");
            let art = &checks.drawn[&object.id];
            assert!(art.appearance.effects.is_empty(), "level {level}: {art:?}");
            // The object (its groups and path, and 2^level segments), its look (a group and as many
            // segments), and both flattened.
            let segments = 1usize << level;
            assert_eq!(before - checks.left.lines, level as usize + segments + 1 + segments + 2 * segments, "level {level}");
            object.appearance = appearance.into();
            object = Node::group(NodeId(10 + u64::from(level)), vec![Arc::new(object)]);
        }
        // The art kept for a member stands for it: with another path there, its look is another.
        let effects = vec![zig_zag(1)];
        let look = look_of(&object, &effects);
        let appearance = Appearance { effects, ..Appearance::default() };
        checks.drawn.insert(NodeId(12), line(12, 0.0, 10.0, vec![]));
        assert!(!draws_look_outline(&object, &appearance, &look, &mut checks));
    }

    /// A group's look has to paint the members' outlines as the members do: the same colors, opacity
    /// and strokes, in the same order. A fill and a stroke on two copies of an outline are those of
    /// one path, and an opaque fill drawn twice is one.
    #[test]
    fn a_groups_look_paints_its_members_alike() {
        // GUARDS: a look with the members' outlines was taken for the group's whatever painted them,
        // so a group with other colors than its look came in live.
        let color = |r: f32, b: f32| Paint::solid(vectorcraft_doc::color::Color::rgb(r, 0.0, b));
        let (red, blue) = (|| color(1.0, 0.0), || color(0.0, 1.0));
        let filled = |paint: Paint| Appearance::basic(paint, Paint::None, 0.0);
        let square = |id: u64, from: f64, a: Appearance| Node::path(NodeId(id), shapes::rectangle(Rect::new(from, 0.0, from + 40.0, 40.0)), a);
        let both = |width: f64| Appearance::basic(red(), blue(), width);
        let object = Node::group(NodeId(1), vec![Arc::new(square(2, 0.0, both(2.0))), Arc::new(square(3, 10.0, filled(blue())))]);
        let effects = vec![zig_zag(1)];
        let appearance = Appearance { effects, ..Appearance::default() };
        let (outlines, _) = live_outlines(&object, &appearance, Knockout::Neutral, &mut HashMap::new()).unwrap();
        let [(first, _), (second, _)] = outlines.paths.as_slice() else { panic!("two members") };
        // Whether the group is live over a look of those outlines painted so, bottom first.
        let live = |object: &Node, look: Vec<(&PathData, Appearance, f32)>| {
            let drawn = (100..).zip(look).map(|(id, (path, a, opacity))| {
                let mut n = Node::path(NodeId(id), path.clone(), a);
                n.opacity = opacity;
                Arc::new(n)
            });
            draws_look_outline(object, &appearance, &Node::group(NodeId(99), drawn.collect()), &mut OutlineChecks::new())
        };
        let stroked = |width: f64| Appearance::basic(Paint::None, blue(), width);
        assert!(live(&object, vec![(first, both(2.0), 1.0), (second, filled(blue()), 1.0)]), "as the members are");
        let apart = vec![(first, filled(red()), 1.0), (first, stroked(2.0), 1.0), (second, filled(blue()), 1.0)];
        assert!(live(&object, apart), "a fill and a stroke apart");
        let twice = vec![(first, filled(red()), 1.0), (first, both(2.0), 1.0), (second, filled(blue()), 1.0)];
        assert!(live(&object, twice), "an opaque fill drawn twice");
        for (what, look) in [
            ("the other order", vec![(second, filled(blue()), 1.0), (first, both(2.0), 1.0)]),
            ("swapped fills", vec![(first, Appearance::basic(blue(), blue(), 2.0), 1.0), (second, filled(red()), 1.0)]),
            ("a stroke left out", vec![(first, filled(red()), 1.0), (second, filled(blue()), 1.0)]),
            ("a stroke under its fill", vec![(first, stroked(2.0), 1.0), (first, filled(red()), 1.0), (second, filled(blue()), 1.0)]),
            ("another stroke width", vec![(first, both(4.0), 1.0), (second, filled(blue()), 1.0)]),
            ("half the opacity", vec![(first, both(2.0), 0.5), (second, filled(blue()), 1.0)]),
        ] {
            assert!(!live(&object, look), "{what}");
        }
        // A member's art kept from its own check has the opacity read after it.
        let mut half = object;
        for c in half.children_mut().unwrap() {
            Arc::make_mut(c).opacity = 0.5;
        }
        let mut checks = OutlineChecks::new();
        checks.drawn.insert(NodeId(3), square(3, 10.0, filled(blue())));
        let kept = with_drawn(&half, &mut checks.drawn, 0);
        assert_eq!(kept.children().unwrap().iter().map(|c| c.opacity).collect::<Vec<_>>(), [0.5; 2]);
        assert!(live(&half, vec![(first, both(2.0), 0.5), (second, filled(blue()), 0.5)]), "half the opacity in both");
    }

    /// A group's own fill is part of what its Zig Zag draws: the look paints it on each member's
    /// outline, above or below them all as the group has it.
    #[test]
    fn a_groups_own_fill_is_compared_with_its_look() {
        // GUARDS: a group with a fill of its own and Zig Zag was compared without the fill, so the
        // look's paint had nothing to stand for and the group kept that look.
        let color = |r: f32, b: f32| Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::rgb(r, 0.0, b)), Paint::None, 0.0);
        let square = |id: u64, from: f64| Node::path(NodeId(id), shapes::rectangle(Rect::new(from, 0.0, from + 40.0, 40.0)), color(1.0, 0.0));
        let object = Node::group(NodeId(1), vec![Arc::new(square(2, 0.0)), Arc::new(square(3, 60.0))]);
        let live = |below: bool, look: &dyn Fn([PathData; 2]) -> Vec<(PathData, Appearance)>| {
            let contents_index = below.then_some(1);
            let appearance = Appearance { effects: vec![zig_zag(1)], contents_index, ..color(0.0, 1.0) };
            let bare = Appearance { effects: vec![zig_zag(1)], ..Appearance::default() };
            let (outlines, _) = live_outlines(&object, &bare, Knockout::Neutral, &mut HashMap::new()).unwrap();
            let [(first, _), (second, _)] = outlines.paths.as_slice() else { panic!("two members") };
            let drawn = (100..).zip(look([first.clone(), second.clone()])).map(|(id, (path, a))| Arc::new(Node::path(NodeId(id), path, a)));
            draws_look_outline(&object, &appearance, &Node::group(NodeId(99), drawn.collect()), &mut OutlineChecks::new())
        };
        let (red, blue) = (|| color(1.0, 0.0), || color(0.0, 1.0));
        let over = |[a, b]: [PathData; 2]| vec![(a.clone(), red()), (b.clone(), red()), (a, blue()), (b, blue())];
        let under = |[a, b]: [PathData; 2]| vec![(a.clone(), blue()), (b.clone(), blue()), (a, red()), (b, red())];
        let without = |[a, b]: [PathData; 2]| vec![(a, red()), (b, red())];
        assert!(live(false, &over), "the fill above the members");
        assert!(live(true, &under), "the fill below them");
        assert!(!live(false, &under), "a look with the fill below them");
        assert!(!live(true, &over), "a look with the fill above them");
        assert!(!live(false, &without), "a look without the fill");
    }

    /// A group's look has to draw a nested group's members together as that group does: its opacity
    /// and blend mode go on them as one, isolation keeps their blending in it, and Knockout Group
    /// leaves only the topmost where they overlap. A group around one member, or one whose setting
    /// changes nothing, is that member or the members without it.
    #[test]
    fn a_groups_look_composites_its_members_alike() {
        // GUARDS: a nested group's opacity was compared on each of its members, and its isolation and
        // knockout weren't, so a group came in live whose overlaps don't look like its drawn look's.
        type Set = fn(&mut Node);
        const NOTHING: Set = |_| ();
        const HALF: Set = |n| n.opacity = 0.5;
        const MULTIPLY: Set = |n| n.blend = BlendMode::Multiply;
        const ISOLATED: Set = |n| n.isolate = true;
        const KNOCKOUT: Set = |n| n.knockout = Knockout::On;
        const NO_KNOCKOUT: Set = |n| n.knockout = Knockout::Off;
        let color = |r: f32, b: f32| Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::rgb(r, 0.0, b)), Paint::None, 0.0);
        let square = |id: u64, from: f64, a: Appearance| Node::path(NodeId(id), shapes::rectangle(Rect::new(from, 0.0, from + 40.0, 40.0)), a);
        let appearance = Appearance { effects: vec![zig_zag(1)], ..Appearance::default() };
        // Red and blue squares that overlap in a nested group: that group, and each square, set so.
        fn nested<const N: usize>(mut squares: [Node; N], inner: Set, each: Set) -> Node {
            squares.iter_mut().for_each(each);
            let mut group = Node::group(NodeId(4), squares.map(Arc::new).to_vec());
            inner(&mut group);
            group
        }
        let plain = [square(2, 0.0, color(1.0, 0.0)), square(3, 10.0, color(0.0, 1.0))];
        let bare = Node::group(NodeId(1), vec![Arc::new(nested(plain.clone(), NOTHING, NOTHING))]);
        let (outlines, _) = live_outlines(&bare, &appearance, Knockout::Neutral, &mut HashMap::new()).unwrap();
        let [(first, _), (second, _)] = outlines.paths.as_slice() else { panic!("two members") };
        let drawn = [Node::path(NodeId(5), first.clone(), color(1.0, 0.0)), Node::path(NodeId(6), second.clone(), color(0.0, 1.0))];
        for (what, ours, theirs, live) in [
            ("half the opacity on both groups", (HALF, NOTHING), (HALF, NOTHING), true),
            ("half the opacity on the group, and on each square", (HALF, NOTHING), (NOTHING, HALF), false),
            ("Multiply on the group, and on each square", (MULTIPLY, NOTHING), (NOTHING, MULTIPLY), false),
            ("Multiply in two isolated groups", (ISOLATED, MULTIPLY), (ISOLATED, MULTIPLY), true),
            ("Multiply in an isolated group, and in a plain one", (ISOLATED, MULTIPLY), (NOTHING, MULTIPLY), false),
            ("isolation around Normal blending", (ISOLATED, NOTHING), (NOTHING, NOTHING), true),
            ("translucent squares in two knockout groups", (KNOCKOUT, HALF), (KNOCKOUT, HALF), true),
            ("translucent squares in a knockout group, and in a plain one", (KNOCKOUT, HALF), (NO_KNOCKOUT, HALF), false),
            ("opaque squares in a knockout group", (KNOCKOUT, NOTHING), (NO_KNOCKOUT, NOTHING), true),
            // A neutral group in a look that has Knockout Group off, or leaves it neutral, has it off too.
            ("Knockout Group off, and neutral where it is off", (NO_KNOCKOUT, HALF), (NOTHING, HALF), true),
        ] {
            let object = Node::group(NodeId(1), vec![Arc::new(nested(plain.clone(), ours.0, ours.1))]);
            for whole in [Knockout::Off, Knockout::Neutral] {
                let mut look = Node::group(NodeId(99), vec![Arc::new(nested(drawn.clone(), theirs.0, theirs.1))]);
                look.knockout = whole;
                assert_eq!(draws_look_outline(&object, &appearance, &look, &mut OutlineChecks::new()), live, "{what}, in a look with {whole:?}");
            }
        }

        // In a knockout group, a translucent square knocks out what is below it whole, and in a group
        // of its own only as far as it is opaque.
        let [below, above] = plain.clone();
        let object = Node::group(NodeId(1), vec![Arc::new(below), Arc::new(nested([above], NO_KNOCKOUT, HALF))]);
        for (grouped, live) in [(true, true), (false, false)] {
            let [below, mut above] = drawn.clone();
            let above = if grouped {
                nested([above], NO_KNOCKOUT, HALF)
            } else {
                above.opacity = 0.5;
                above
            };
            let mut look = Node::group(NodeId(99), vec![Arc::new(below), Arc::new(above)]);
            look.knockout = Knockout::On;
            assert_eq!(draws_look_outline(&object, &appearance, &look, &mut OutlineChecks::new()), live, "one square, grouped: {grouped}");
        }

        // One square alone in a translucent group is that square at the group's opacity.
        let alone = |n: &Node, inner: Set, each: Set| {
            let (mut n, id) = (n.clone(), NodeId(n.id.0 + 10));
            each(&mut n);
            let mut group = Node::group(id, vec![Arc::new(n)]);
            inner(&mut group);
            Node::group(NodeId(1), vec![Arc::new(group)])
        };
        let (object, look) = (alone(&plain[0], HALF, NOTHING), alone(&drawn[0], NOTHING, HALF));
        assert!(draws_look_outline(&object, &appearance, &look, &mut OutlineChecks::new()), "one square");

        // A path's opacity goes on its fill and stroke as one, as a group's around them does.
        let blue = || Paint::solid(vectorcraft_doc::color::Color::rgb(0.0, 0.0, 1.0));
        let mut both = square(2, 0.0, Appearance::basic(blue(), blue(), 4.0));
        both.opacity = 0.5;
        let object = Node::group(NodeId(1), vec![Arc::new(both)]);
        let apart = [
            Node::path(NodeId(5), first.clone(), Appearance::basic(blue(), Paint::None, 0.0)),
            Node::path(NodeId(6), first.clone(), Appearance::basic(Paint::None, blue(), 4.0)),
        ];
        for (inner, each, live) in [(HALF, NOTHING, true), (NOTHING, HALF, false)] {
            let look = Node::group(NodeId(99), vec![Arc::new(nested(apart.clone(), inner, each))]);
            assert_eq!(draws_look_outline(&object, &appearance, &look, &mut OutlineChecks::new()), live, "a fill and a stroke");
        }
    }

    /// By the Non-Zero rule, two nested squares in one compound path fill it whole when they run the
    /// same way round and leave a hole when they don't. A look whose inner square runs the other way
    /// isn't the object's, in a group or alone, and one whose squares both do is. By the Even-Odd rule
    /// they leave the hole either way.
    #[test]
    fn a_compound_paths_look_runs_round_as_it_does() {
        // GUARDS: the outlines were compared without the way round they run, so an object came in live
        // that fills the hole its drawn look has.
        let black = || Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        let appearance = Appearance { effects: vec![zig_zag(1)], ..black() };
        let squares = [shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0))];
        let compound = |id: u64, paths: &[PathData], rule: FillRule| {
            let children = (id + 1..).zip(paths).map(|(id, p)| Arc::new(Node::path(NodeId(id), p.clone(), black()))).collect();
            let mut n = Node::new(NodeId(id), NodeKind::Compound { children, rule });
            n.appearance = black().into();
            n
        };
        // The path with its corners in the other order: Zig Zag with corner points draws straight sides.
        let reversed = |p: &PathData| {
            let corners = |s: &craft_geom::SubPath| s.anchors.iter().rev().map(|a| a.p).collect::<Vec<_>>();
            PathData::new(p.subpaths.iter().map(|s| craft_geom::SubPath::polyline(&corners(s), s.closed)).collect())
        };
        for (rule, hole_alike) in [(FillRule::NonZero, false), (FillRule::EvenOdd, true)] {
            let alone = compound(10, &squares, rule);
            let group = Node::group(NodeId(1), vec![Arc::new(alone.clone())]);
            for (what, object, appearance) in
                [("alone", &alone, appearance.clone()), ("in a group", &group, Appearance { items: vec![], ..appearance.clone() })]
            {
                let (outlines, _) = live_outlines(object, &appearance, Knockout::Neutral, &mut HashMap::new()).unwrap();
                let [(drawn, _)] = outlines.paths.as_slice() else { panic!("one compound path") };
                let [outer, inner] = drawn.subpaths.as_slice() else { panic!("two squares") };
                let (outer, inner) = (PathData::single(outer.clone()), PathData::single(inner.clone()));
                let live = |paths: &[PathData]| {
                    let look = Node::group(NodeId(99), vec![Arc::new(compound(50, paths, rule))]);
                    draws_look_outline(object, &appearance, &look, &mut OutlineChecks::new())
                };
                assert!(live(&[outer.clone(), inner.clone()]), "{rule:?}, {what}: as drawn");
                assert!(live(&[reversed(&inner), reversed(&outer)]), "{rule:?}, {what}: both the other way round");
                assert_eq!(live(&[outer, reversed(&inner)]), hole_alike, "{rule:?}, {what}: the inner one the other way round");
            }
        }

        // One path round a square and then, over a line it also comes back by, round one in it, large
        // and small beside the outer one, and in steps shorter than the outlines may lie apart: Zig
        // Zag of no size leaves it where it is.
        let flat = effect("distort.zigZag", serde_json::json!({"size": 0.0, "relative": false, "ridges": 1, "points": "corner"}));
        let appearance = Appearance { effects: vec![flat], ..black() };
        for (side, from, to, steps) in [(40.0, 10.0, 30.0, 1), (1000.0, 10.0, 20.0, 1), (40.0, 10.0, 30.0, 100)] {
            let round = |inner: Vec<[f64; 2]>| {
                let outer = [[0.0, 0.0], [side, 0.0], [side, side], [0.0, side], [0.0, 0.0]];
                let points: Vec<_> = outer.into_iter().chain(inner).map(|[x, y]| craft_geom::Point::new(x, y)).collect();
                PathData::single(craft_geom::SubPath::polyline(&points, true))
            };
            let corners = [[from, from], [to, from], [to, to], [from, to], [from, from]];
            let between = |a: [f64; 2], b: [f64; 2], t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            let sides = corners.windows(2).flat_map(|c| (0..steps).map(move |k| between(c[0], c[1], f64::from(k) / f64::from(steps))));
            let inner: Vec<_> = sides.chain([[from, from]]).collect();
            let other_way: Vec<_> = inner.iter().rev().copied().collect();
            let object = Node::path(NodeId(1), round(inner.clone()), appearance.clone());
            for (inner, live) in [(inner, true), (other_way, false)] {
                let look = Node::group(NodeId(99), vec![Arc::new(Node::path(NodeId(2), round(inner), black()))]);
                assert_eq!(
                    draws_look_outline(&object, &appearance, &look, &mut OutlineChecks::new()),
                    live,
                    "{from} to {to} in {side}, {steps} steps"
                );
            }
        }
    }

    /// A hidden member keeps its plain outline in the bounds that a group's effect works from: a
    /// group with a shown line and a hidden one that has a Pucker of its own bloats about the
    /// center of the two plain lines, and not about that of the hidden line puckered.
    #[test]
    fn a_hidden_members_own_effect_does_not_move_the_groups_center() {
        // Puckered by 100%, the hidden line runs from 25 to 125, which would put the group's center
        // at 62.5 instead of 50.
        let puckered = effect("distort.puckerBloat", serde_json::json!({"amount": -100.0}));
        let mut hidden = line(3, 50.0, 100.0, vec![puckered.clone()]);
        let mut checks = OutlineChecks::new();
        let plain = line(3, 50.0, 100.0, vec![]);
        assert!(draws_look_outline(&plain, &hidden.appearance, &look_of(&plain, &[puckered]), &mut checks));
        assert!(checks.drawn.contains_key(&hidden.id), "the hidden line's own check keeps its art");
        hidden.visible = false;
        let group = Node::group(NodeId(1), vec![Arc::new(line(2, 0.0, 40.0, vec![])), Arc::new(hidden)]);
        let pucker = effect("distort.puckerBloat", serde_json::json!({"amount": 50.0}));
        let appearance = Appearance { effects: vec![pucker], ..Appearance::default() };
        // By hand: about (50, 0), the shown line's ends go halfway to (25, 0) and (45, 0), and its
        // handles as far the other way; all stay on the line y = 0 between (-25, 0) and (45, 0).
        let mut look = craft_geom::SubPath::polyline(&[craft_geom::Point::new(25.0, 0.0), craft_geom::Point::new(45.0, 0.0)], false);
        look.anchors[0].h_out = craft_geom::Point::new(-25.0, 0.0);
        look.anchors[1].h_in = craft_geom::Point::new(35.0, 0.0);
        let black = Appearance::basic(Paint::solid(vectorcraft_doc::color::Color::BLACK), Paint::None, 0.0);
        let look = Node::group(NodeId(98), vec![Arc::new(Node::path(NodeId(99), PathData::single(look), black))]);
        assert!(draws_look_outline(&group, &appearance, &look, &mut checks));
    }

    /// A group whose member (here a group in it) is moved by a live Transform effect doesn't take
    /// a fill of its own: that would paint the member where it was, not where it is drawn.
    #[test]
    fn a_group_with_a_reshaped_member_takes_no_fill_of_its_own() {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        use vectorcraft_color::Color;
        let st = ArtStyle { simple: true, items: vec![StyleItem::Fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)))], ..ArtStyle::default() };
        let plain = Node::group(NodeId(1), vec![square(2, Paint::solid(Color::rgb(1.0, 0.0, 0.0)))]);
        assert!(group_paints(&Node::group(NodeId(3), vec![Arc::new(plain.clone())]), &st));
        let mut moved = plain;
        let mut merged = moved.clone();
        let transform = vectorcraft_effects::new_effect("distort.transform", &serde_json::json!({ "moveH": 5.0 })).unwrap();
        moved.appearance.effects.push(transform);
        assert!(!group_paints(&Node::group(NodeId(3), vec![Arc::new(moved)]), &st));
        // Nor one whose member draws a Pathfinder result in place of its own members.
        merged.appearance.effects.push(vectorcraft_effects::new_effect("pathfinder.add", &serde_json::json!({})).unwrap());
        assert!(!group_paints(&Node::group(NodeId(3), vec![Arc::new(merged.clone())]), &st));
        // An effect that is hidden doesn't reshape the member: the group still takes its fill.
        for e in &mut merged.appearance.effects {
            e.visible = false;
        }
        assert!(group_paints(&Node::group(NodeId(3), vec![Arc::new(merged)]), &st));
    }

    /// A clipping group, and a compound shape, don't take a fill of their own: they keep their
    /// drawn look.
    #[test]
    fn a_clipping_group_or_a_compound_shape_takes_no_fill_of_its_own() {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        use vectorcraft_color::Color;
        let st = ArtStyle { simple: true, items: vec![StyleItem::Fill(Paint::solid(Color::rgb(0.0, 0.0, 1.0)))], ..ArtStyle::default() };
        let members = || vec![square(1, Paint::solid(Color::rgb(1.0, 0.0, 0.0))), square(2, Paint::solid(Color::rgb(1.0, 0.0, 0.0)))];
        assert!(group_paints(&Node::group(NodeId(3), members()), &st));
        let mut clipping = Node::group(NodeId(3), members());
        if let NodeKind::Group { clip, .. } = &mut clipping.kind {
            *clip = true;
        }
        assert!(!group_paints(&clipping, &st));
        let mut compound = Node::group(NodeId(3), members());
        compound.extras_mut().compound_shape = true;
        assert!(compound.is_compound_shape());
        assert!(!group_paints(&compound, &st));
    }

    /// A group's fill paints its members' outlines, so a group takes one only where every member has
    /// one: not a symbol instance, an image or a member whose fill is moved on its own. Over a live
    /// blend or envelope, or a member with an opacity mask, it is checked against the group's drawn
    /// look. A clipping group is painted along its clipping path alone, so of what it clips only
    /// blends and envelopes matter.
    #[test]
    fn a_group_takes_a_fill_only_over_members_that_draw_their_outline() {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        use vectorcraft_color::Color;
        let (red, blue) = (|| Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let st = ArtStyle { simple: true, items: vec![StyleItem::Fill(blue)], ..ArtStyle::default() };
        let instance = || Arc::new(Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY }));
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let blend = || {
            let kind = NodeKind::Blend { children: vec![square(6, red()), square(7, red())], spec: Default::default() };
            Arc::new(Node::new(NodeId(5), kind))
        };
        let mut unseen_blend = Node::clone(&blend());
        unseen_blend.visible = false;
        let masked = |disabled: bool| {
            let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(6), vec![]), true);
            mask.disabled = disabled;
            let mut n = Node::clone(&square(5, red()));
            n.extras_mut().mask = Some(Box::new(mask));
            Arc::new(n)
        };
        let mut unseen = Node::clone(&instance());
        unseen.visible = false;
        let with_effect = |id: &str, params: serde_json::Value| {
            let mut n = Node::clone(&square(5, red()));
            n.appearance.items[0].effects_mut().push(vectorcraft_effects::new_effect(id, &params).unwrap());
            Arc::new(n)
        };
        let clipped = |first: Arc<Node>, art: Arc<Node>| {
            let mut g = Node::group(NodeId(8), vec![first, art]);
            if let NodeKind::Group { clip, .. } = &mut g.kind {
                *clip = true;
            }
            Arc::new(g)
        };
        // Whether the group takes the fill, and whether it is checked against its look then.
        let look = Node::group(NodeId(10), vec![]);
        let checked =
            |group: &Node, look: &Node| group_as_shown(group, look, (&HashMap::new(), &HashSet::new()), &HashSet::from([NodeId(20)])).is_some();
        for (what, member, takes, checks) in [
            ("a symbol instance", instance(), false, true),
            ("an image", Arc::new(Node::new(NodeId(5), NodeKind::Image(Box::new(image)))), false, true),
            ("a blend", blend(), true, true),
            ("a hidden blend", Arc::new(unseen_blend.clone()), true, false),
            ("a hidden symbol instance", Arc::new(unseen), true, false),
            ("an opacity mask", masked(false), true, true),
            ("a disabled opacity mask", masked(true), true, false),
            ("a fill moved on its own", with_effect("distort.transform", serde_json::json!({ "moveH": 5.0 })), false, true),
            ("a fill with a shadow", with_effect("stylize.dropShadow", serde_json::json!({})), true, false),
            ("art in a clipping group", clipped(square(5, Paint::None), instance()), true, false),
            ("a blend in a clipping group", clipped(square(5, Paint::None), blend()), true, true),
            ("a clipping path that is a symbol instance", clipped(instance(), square(5, red())), false, true),
        ] {
            // In the group itself and in a group in it.
            let group = Node::group(NodeId(3), vec![square(4, red()), member.clone()]);
            assert_eq!((group_paints(&group, &st), checked(&group, &look)), (takes, checks), "{what}");
            let inner = Arc::new(Node::group(NodeId(9), vec![member]));
            let group = Node::group(NodeId(3), vec![square(4, red()), inner]);
            assert_eq!((group_paints(&group, &st), checked(&group, &look)), (takes, checks), "{what}, in a group");
        }
        // One missing outline is enough, whatever else is in the group.
        assert!(!group_paints(&Node::group(NodeId(3), vec![blend(), instance()]), &st));
        // A hidden group hides its members with it, and is checked as it shows; a member hidden beside
        // a shown one has a state of its own and stays hidden.
        let mut hidden_look = look.clone();
        hidden_look.visible = false;
        assert!(checked(&Node::group(NodeId(3), vec![Arc::new(unseen_blend.clone())]), &hidden_look));
        assert!(!checked(&Node::group(NodeId(3), vec![square(4, red()), Arc::new(unseen_blend)]), &hidden_look));
        // A mask that is on in the look is checked over plain members too, on the look itself or in it,
        // also where the group has one, which can be another. A disabled one isn't.
        for (disabled, checks) in [(false, true), (true, false)] {
            let mask = masked(disabled).extras().mask.clone();
            let plain = Node::group(NodeId(3), vec![square(4, red())]);
            let (mut on_look, mut on_group) = (look.clone(), plain.clone());
            on_look.extras_mut().mask = mask.clone();
            assert_eq!(checked(&plain, &on_look), checks, "disabled: {disabled}");
            assert_eq!(checked(&plain, &Node::group(NodeId(10), vec![masked(disabled)])), checks, "in the look, disabled: {disabled}");
            on_group.extras_mut().mask = mask;
            assert_eq!(checked(&on_group, &on_look), checks, "on both, disabled: {disabled}");
            assert!(!checked(&on_group, &look), "on the group alone, disabled: {disabled}");
            // Compared with a look that has one on something in it, the group keeps its own.
            let in_look = Node::group(NodeId(10), vec![masked(disabled)]);
            let shown = group_as_shown(&on_group, &in_look, (&HashMap::new(), &HashSet::new()), &HashSet::new());
            assert_eq!(shown.map(|g| g.extras().mask.is_some()), checks.then_some(true), "disabled: {disabled}");
            let mut hidden = on_look;
            hidden.visible = false;
            assert_eq!(checked(&plain, &hidden), checks, "hidden, disabled: {disabled}");
        }
        // Nor does one on something in the look that isn't drawn: hidden, or a copy (object 20).
        let (mut unseen, mut copy) = (Node::clone(&masked(false)), Node::clone(&masked(false)));
        unseen.visible = false;
        copy.id = NodeId(20);
        for undrawn in [unseen, copy] {
            let plain = Node::group(NodeId(3), vec![square(4, red())]);
            assert!(!checked(&plain, &Node::group(NodeId(10), vec![square(11, red()), Arc::new(undrawn)])));
        }
        // The look's knockout is the group's.
        let mut knocked_out = look;
        knocked_out.knockout = Knockout::On;
        let group = group_as_shown(&Node::group(NodeId(3), vec![blend()]), &knocked_out, (&HashMap::new(), &HashSet::new()), &HashSet::new());
        assert_eq!(group.map(|g| g.knockout), Some(Knockout::On));
        // Members nested past the reader's limit count as ones that don't.
        let deep = (0..=MAX_DEPTH).fold(square(4, red()), |n, _| Arc::new(Node::group(NodeId(3), vec![n])));
        assert!(!group_paints(&deep, &st));
        // A gradient's place across the group isn't read, whichever way the style gives it.
        let gradient = vectorcraft_color::gradient::GradientPaint::new(vectorcraft_color::gradient::Gradient::default());
        let shaded = ArtStyle { simple: true, items: vec![StyleItem::Fill(Paint::Gradient(Box::new(gradient)))], ..ArtStyle::default() };
        assert!(!group_paints(&Node::group(NodeId(3), vec![square(4, red())]), &shaded));
    }

    /// A compound path that has an effect from its paths keeps its drawn look: its art style would replace the effect. One
    /// with a shadow alone takes the style, and so does a path with either.
    #[test]
    fn a_compound_path_with_an_effect_of_its_paths_keeps_its_drawn_look() {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        let red = || Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let st = ArtStyle { plain: true, simple: true, items: vec![StyleItem::Fill(red())], ..ArtStyle::default() };
        let (gradients, patterns, names, v7_patterns) = (HashMap::new(), HashMap::new(), ShownNames::default(), HashSet::new());
        let paints = StylePaints {
            gradients: &gradients,
            patterns: &patterns,
            names: &names,
            v7_patterns: &v7_patterns,
            brushes: &[],
            kept: &[],
            taken: &[],
            sections: &HashMap::new(),
            art: &HashMap::new(),
            arrowheads: &HashMap::new(),
            copies: None,
            space: Affine::IDENTITY,
            turn: 0.0,
            framed: false,
        };
        let look = Node::group(NodeId(4), vec![square(5, red())]);
        // Whether `n` takes the style: with its drawn look, and where the file has none.
        let takes = |n: &Node| {
            let with_look = styled(n, &look, &st, &paints, &mut OutlineChecks::new());
            [with_look, unmatched_appearance(n, &st, &paints)].map(|taken| taken.is_some())
        };
        let compound = Node::new(NodeId(1), NodeKind::Compound { children: vec![square(2, Paint::None)], rule: Default::default() });
        assert_eq!(takes(&compound), [true; 2]);
        for (id, taken) in [("distort.transform", false), ("stylize.dropShadow", true)] {
            let params = vectorcraft_effects::default_params(id).unwrap();
            let effect = vectorcraft_doc::Effect { id: id.into(), params, visible: true };
            let found = [compound.clone(), Node::clone(&square(3, Paint::None))].map(|mut n| {
                n.appearance.effects.push(effect.clone());
                takes(&n)
            });
            assert_eq!(found, [[taken; 2], [true; 2]], "{id}");
        }
    }

    /// A compound path with an accepted style loses the look made from its members' looks.
    #[test]
    fn a_compound_paths_own_style_clears_its_parts_look() {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let style = ArtStyle { plain: true, simple: true, items: vec![StyleItem::Fill(red.clone())], ..ArtStyle::default() };
        let look = Node::group(NodeId(10), vec![square(11, red.clone())]);
        let object = Node::new(NodeId(12), NodeKind::Compound { children: vec![square(13, Paint::None)], rule: FillRule::NonZero });
        let id = object.id;
        let name = "Red".to_owned();
        let mut reader = Reader::new(&[]);
        reader.open(Kind::Compound, false).unwrap();
        reader.hidden_ids.insert(id);
        reader.part_looks.insert(id, PartLook { look: look.clone(), boxes: vec![] });
        reader.styles.insert(name.clone(), style);
        reader.frames.last_mut().unwrap().children.extend([look, object]);
        reader.set_after_object(true);

        reader.style_marker(&[V::Num(1.0), V::Name(name)], false);

        let children = &reader.frames.last().unwrap().children;
        let [object] = children.as_slice() else { panic!("the style takes the drawn look's place") };
        assert_eq!(object.id, id);
        assert_eq!(object.appearance.fill().unwrap().paint, red);
        assert!(!reader.part_looks.contains_key(&id));
    }

    /// A reader with room for the styles of objects to have `room` parts in all, and with the style "Two" of a
    /// red fill below a blue one, which paths take, and the style "Unread", which no object takes.
    fn reader_of_styles(room: usize) -> Box<Reader<'static>> {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        let mut reader = Reader::new(&[]);
        reader.style_room = super::super::types::StyleRoom::of(room);
        let fill = |r, b| StyleItem::Fill(Paint::solid(vectorcraft_color::Color::rgb(r, 0.0, b)));
        let items = vec![fill(1.0, 0.0), fill(0.0, 1.0)];
        let two = ArtStyle { plain: true, simple: true, items, counted: 2, ..ArtStyle::default() };
        reader.styles.insert("Unread".into(), ArtStyle { plain: false, simple: false, ..two.clone() });
        reader.styles.insert("Two".into(), two);
        reader.open(Kind::Group, false).unwrap();
        reader
    }

    /// The fills of the path that `reader` reads next, with the art style `style`: with a drawn look of one
    /// fill (`1 (style) XW`), or without one (`0 (style) XW`).
    fn fills_with_style(reader: &mut Reader<'_>, id: u64, style: &str, look: bool) -> usize {
        let object = Node::clone(&square(id, Paint::None));
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let children = &mut reader.frames.last_mut().unwrap().children;
        children.extend(look.then(|| Node::group(NodeId(id + 1), vec![square(id + 2, red)])));
        children.push(object);
        if look {
            reader.hidden_ids.insert(NodeId(id));
        }
        reader.set_after_object(true);
        reader.style_marker(&[V::Num(f64::from(u8::from(look))), V::Name(style.into())], false);
        let last = reader.frames.last().unwrap().children.last().unwrap();
        let drawn = last.children().and_then(|c| c.first()).map_or(last, |n| &**n);
        drawn.appearance.items.iter().filter(|i| !i.paint().is_none()).count()
    }

    /// Past the room for the fills, strokes and effects of the objects' styles, an object keeps its drawn
    /// look, and one without a look what it is written with, with a note.
    #[test]
    fn objects_past_the_room_for_styles_keep_their_drawn_look_with_a_note() {
        for look in [true, false] {
            let mut reader = reader_of_styles(5);
            let transparency = (0.5, BlendMode::Multiply, true, Knockout::On);
            if !look {
                let style = reader.styles.get_mut("Two").unwrap();
                style.transparency = Some(transparency);
                style.transparency_knockout_shape = true;
            }
            let fills = [10, 20].map(|id| fills_with_style(&mut reader, id, "Two", look));
            assert_eq!((fills, reader.style_room.held()), ([2, 2], 4), "look: {look}");
            assert!(reader.warnings.is_empty(), "{:?}", reader.warnings);
            assert_eq!(fills_with_style(&mut reader, 30, "Two", look), usize::from(look), "past the room");
            if !look {
                let object = reader.frames.last().unwrap().children.last().unwrap();
                assert_eq!((object.opacity, object.blend, object.isolate, object.knockout), transparency);
                assert!(object.knockout_shape);

                let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
                instance.opacity = 0.75;
                let own = (instance.opacity, instance.blend, instance.isolate, instance.knockout, instance.knockout_shape);
                reader.frames.last_mut().unwrap().children.push(instance);
                reader.set_after_object(true);
                reader.style_marker(&[V::Num(0.0), V::Name("Two".into())], false);
                let instance = reader.frames.last().unwrap().children.last().unwrap();
                assert_eq!((instance.opacity, instance.blend, instance.isolate, instance.knockout, instance.knockout_shape), own);
            }
            assert_eq!((reader.style_room.held(), reader.warnings.as_slice()), (4, &[super::super::types::STYLES_PAST_LIMIT.to_string()][..]));
            assert!(crate::is_loss(&reader.warnings[0]));
        }
    }

    /// The styles of a large file all have room: 100,000 objects with a style of 11 fills, strokes and
    /// effects each. Styles that no object takes are read for a limited number of objects.
    #[test]
    fn a_large_file_has_room_for_its_styles() {
        use super::super::types::{NodeRoom, StyleRoom};
        let mut room = StyleRoom::of(NodeRoom::of(0).most);
        let taken = (0..100_000).filter(|_| {
            let fits = room.read(11);
            room.hold(if fits { 11 } else { 0 });
            fits
        });
        assert_eq!(taken.count(), 100_000);
        assert_eq!(room.held(), 1_100_000);
        let mut unread = StyleRoom::of(10);
        assert_eq!((0..100).filter(|_| unread.read(5)).count(), 32);
        assert!(!unread.read(usize::MAX));
    }

    /// An object that doesn't take its style holds none of it, so the styles of later objects have the room.
    #[test]
    fn styles_that_objects_do_not_take_leave_the_room_to_others() {
        let mut reader = reader_of_styles(2);
        for id in [10, 20, 30] {
            assert_eq!(fills_with_style(&mut reader, id, "Unread", true), 1);
        }
        assert_eq!((reader.style_room.held(), reader.warnings.len()), (0, 0), "{:?}", reader.warnings);
        assert_eq!(fills_with_style(&mut reader, 40, "Two", true), 2);
        assert_eq!(reader.style_room.held(), 2);
    }

    #[test]
    fn dashed_type_holds_style_parts_while_it_waits() {
        use crate::import::ai::style::{ArtStyle, StyleItem};
        use vectorcraft_doc::{Dash, StrokeAlign};

        let mut reader = reader_of_styles(2);
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let stroke = StyleItem::Stroke {
            paint: black.clone(),
            width: 2.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dash: Some(Dash { pattern: vec![6.0, 4.0], offset: 0.0, align_corners: true }),
            profile: None,
            align: StrokeAlign::Center,
            gradient_mode: StrokeGradientMode::Within,
            brush: None,
            arrows: None,
            pattern: None,
        };
        reader.styles.insert("Dashed".into(), ArtStyle { plain: true, items: vec![stroke], counted: 1, ..Default::default() });
        let mut slot = Node::group(NodeId(10), vec![]);
        slot.name = Some(format!("{}0", super::super::document::TEXT_SLOT));
        let look = Node::group(NodeId(11), vec![square(12, black)]);
        reader.frames.last_mut().unwrap().children.extend([look, slot]);
        reader.hidden_ids.insert(NodeId(10));
        reader.set_after_object(true);
        reader.style_marker(&[V::Num(1.0), V::Name("Dashed".into())], false);

        let [waiting] = reader.dashed_type.as_slice() else { panic!("expected one waiting style") };
        assert_eq!((waiting.slot, waiting.look), (NodeId(10), Some(NodeId(11))));
        assert_eq!(reader.style_room.held(), 1);
        assert!(!reader.styles_past_limit());
        assert_eq!(fills_with_style(&mut reader, 20, "Two", true), 1);
        assert!(reader.styles_past_limit());
    }

    /// An image draws no stroke, so an image with a brush in its art style keeps its drawn look.
    #[test]
    fn an_image_with_a_brush_keeps_its_drawn_look() {
        use super::super::super::brush::{Tool, parse_tool_object};
        let tool = "Adobe Calligraphic Brush Tool"; // brand-ok: the filter's name in the files
        let text = format!(
            "%AI9_BeginArtStyles\n/KnownStyle :\n(Inked) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n({tool}) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
             /StrokeStyle : 0 R\n0 1 1 0 1 0 0 XA\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n\
             6 /Real (Diameter) ,\n2 /Real (DiameterVariation) ,\n2 /Int (DiameterDependsOn) ,\n\
             40 /Real (Roundness) ,\n10 /Real (RoundnessVariation) ,\n5 /Int (RoundnessDependsOn) ,\n\
             30 /Real (Angle) ,\n180 /Real (AngleVariation) ,\n6 /Int (AngleDependsOn) ,\n0 /Int (AngleRelativeTo) ,\n\
             /GObjRef : (N) ({tool}) /PluginObject ; (Brush) ,\n; /Dict ;\n /Part ,\n;\n /Part ,\n;\n%AI9_EndArtStyles\n"
        );
        let styles = crate::import::ai::style::art_styles(text.as_bytes());
        let st = &styles["Inked"];
        let brushes = [parse_tool_object(Tool::Calligraphic, "N", "1 4 8 30 50 -150 210 2 5 6 0").unwrap()];
        let (gradients, patterns, names, v7_patterns) = (HashMap::new(), HashMap::new(), ShownNames::default(), HashSet::new());
        let paints = StylePaints {
            gradients: &gradients,
            patterns: &patterns,
            names: &names,
            v7_patterns: &v7_patterns,
            brushes: &brushes,
            kept: &[true],
            taken: &[],
            sections: &HashMap::new(),
            art: &HashMap::new(),
            arrowheads: &HashMap::new(),
            copies: None,
            space: Affine::IDENTITY,
            turn: 0.0,
            framed: false,
        };
        let look = Node::group(NodeId(1), vec![square(2, Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)))]);
        let checks = &mut OutlineChecks::new();
        assert!(styled(&square(3, Paint::None), &look, st, &paints, checks).is_some(), "a path takes the style");
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        assert!(styled(&Node::new(NodeId(4), NodeKind::Image(Box::new(image))), &look, st, &paints, checks).is_none());
    }

    #[test]
    fn a_gradient_of_a_stroke_is_read_where_the_look_draws_nothing() {
        use vectorcraft_color::gradient::GradientPaint;
        let gradients = HashMap::from([("G".to_string(), Gradient::default())]);
        let (patterns, names, v7_patterns) = (HashMap::new(), ShownNames::default(), HashSet::new());
        let paints = StylePaints {
            gradients: &gradients,
            patterns: &patterns,
            names: &names,
            v7_patterns: &v7_patterns,
            brushes: &[],
            kept: &[],
            taken: &[],
            sections: &HashMap::new(),
            art: &HashMap::new(),
            arrowheads: &HashMap::new(),
            copies: None,
            space: Affine::IDENTITY,
            turn: 0.0,
            framed: false,
        };
        let placements = LookPlacements { placed: HashMap::new(), moved: HashMap::new(), drawn: HashMap::new() };
        let paint = GradientPaint { swatch: Some("G".into()), ..GradientPaint::new(Gradient::default()) };
        let read = |mode, shows, stacked, look: &Node| stroke_gradient(&paint, mode, (shows, stacked), look, &placements, &paints).is_some();
        // GUARDS: a look of a path without paint counted as one that draws, for its bounds. A group's own fill draws it.
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let group_fill = |visible, opacity| {
            let mut group = Node::group(NodeId(1), vec![square(2, Paint::None)]);
            group.appearance = Appearance::basic(black.clone(), Paint::None, 0.0).into();
            for item in &mut group.appearance.items {
                if let AppearanceItem::Fill(f) = item {
                    (f.visible, f.opacity) = (visible, opacity);
                }
            }
            group
        };
        // The object in a group that `n` is, at 0% opacity. The fill of `n` draws on it, and its own doesn't draw.
        let clear_member = |mut n: Node| {
            for member in n.children_mut().into_iter().flatten() {
                Arc::make_mut(member).opacity = 0.0;
            }
            n
        };
        let filled_around =
            |n: Node| Node { appearance: Appearance::basic(black.clone(), Paint::None, 0.0).into(), ..Node::group(NodeId(3), vec![Arc::new(n)]) };
        let unpainted = || Node::group(NodeId(1), vec![square(2, Paint::None)]);
        let nothing = [
            Node::group(NodeId(1), vec![]),
            unpainted(),
            group_fill(false, 1.0),
            group_fill(true, 0.0),
            clear_member(Node::group(NodeId(1), vec![square(2, black.clone())])),
            clear_member(Node::group(NodeId(3), vec![Arc::new(group_fill(true, 1.0))])),
        ];
        let drawn = [
            Node::group(NodeId(1), vec![square(2, black.clone())]),
            group_fill(true, 1.0),
            Node::group(NodeId(3), vec![Arc::new(group_fill(true, 1.0))]),
            filled_around(unpainted()),
            clear_member(group_fill(true, 1.0)),
            clear_member(filled_around(unpainted())),
        ];
        for (mode, on_a_path) in [(StrokeGradientMode::Along, true), (StrokeGradientMode::Across, false), (StrokeGradientMode::Within, false)] {
            for stacked in [false, true] {
                for look in &nothing {
                    assert!(read(mode, true, stacked, look), "{mode:?} over a look that draws nothing, on a path: {stacked}: {look:?}");
                }
                for look in &drawn {
                    assert!(read(mode, false, stacked, look), "{mode:?} on a stroke that is off, on a path: {stacked}");
                    assert_eq!(read(mode, true, stacked, look), stacked && on_a_path, "{mode:?} on a path: {stacked}: {look:?}");
                }
            }
        }
    }

    /// The style `Fx`: `effects` (each a filter's name and its dictionary's keys) on the whole
    /// object, over a fill and a stroke that `paints` turns on (`0 1`: the fill paints blue).
    fn effects_style(effects: &[(&str, &str)], paints: &str) -> crate::import::ai::style::ArtStyle {
        let filters: String = effects
            .iter()
            .map(|(name, keys)| {
                format!("/BasicFilter :\n({name}) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{keys}; /Dict ;\n /Part ,\n")
            })
            .collect();
        let text = format!(
            "%AI9_BeginArtStyles\n/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             {filters}/CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/StrokeStyle : 0 1 0 0 0 Xy\n0 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n\
             /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n\
             /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n{paints} Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
             ;\n /Part ,\n;\n%AI9_EndArtStyles\n"
        );
        crate::import::ai::style::art_styles(text.as_bytes()).remove("Fx").unwrap_or_default()
    }

    /// An image, with an opacity mask or without, takes a style of a Warp, under fills and strokes that
    /// paint nothing, and no style with a geometry effect other than Warps and Transforms: those keep
    /// its drawn look. A path that the style paints nothing on keeps its drawn look with the Warp too.
    #[test]
    fn an_image_takes_a_style_of_a_warp() {
        // GUARDS: an image with a Warp in its art style came in as its drawn look.
        let warp = ("Adobe Deform", "1 /Int (DeformStyle) ,\n0.4 /Real (DeformValue) ,\n"); // brand-ok: the filter's name in the files
        let (gradients, patterns, names, v7_patterns) = (HashMap::new(), HashMap::new(), ShownNames::default(), HashSet::new());
        let paints = StylePaints {
            gradients: &gradients,
            patterns: &patterns,
            names: &names,
            v7_patterns: &v7_patterns,
            brushes: &[],
            kept: &[],
            taken: &[],
            sections: &HashMap::new(),
            art: &HashMap::new(),
            arrowheads: &HashMap::new(),
            copies: None,
            space: Affine::IDENTITY,
            turn: 0.0,
            framed: false,
        };
        let look = Node::group(NodeId(1), vec![square(2, Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)))]);
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(4), NodeKind::Image(Box::new(image)));
        let st = effects_style(&[warp], "0 0");
        assert!(st.image_shape && !st.simple, "{st:?}");
        let checks = &mut OutlineChecks::new();
        let ap = styled(&image, &look, &st, &paints, checks).expect("an image takes one Warp");
        let ids: Vec<&str> = ap.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["warp.arc"]);
        // The image's own look: none of the look's fills and strokes.
        assert!(ap.items.is_empty(), "{ap:?}");
        // Under an opacity mask too, and not on a path that it paints nothing on.
        let mut masked = image.clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::group(NodeId(7), vec![]), true)));
        let under = styled(&masked, &look, &st, &paints, checks).expect("an image with an opacity mask takes the Warp");
        assert_eq!(under.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["warp.arc"]);
        assert!(styled(&square(3, Paint::None), &look, &st, &paints, checks).is_none());
        // A Warp or a Transform over a fill that paints, a Warp with a geometry effect other than a
        // Transform, and the other geometry effects.
        let still = ("Adobe Punk and Bloat", "0 /Real (d_factor) ,\n");
        let transform = ("Adobe Transform", "5 /Real (moveH_Pts) ,\n0.5 /Real (rotate_Radians) ,\n0 /Bool (transformPatterns) ,\n");
        let others: [(&[(&str, &str)], &str); _] = [
            (&[warp], "0 1"),
            (&[transform], "0 1"),
            (&[warp, still], "0 0"),
            (&[still, warp], "0 0"),
            (&[("Adobe Twirl", "45 /Real (angle) ,\n")], "0 0"),
            (&[("Adobe Free Distort", "")], "0 0"),
            (&[("Adobe Punk and Bloat", "-50 /Real (d_factor) ,\n")], "0 0"),
            (&[("Adobe Zigzag", "3 /Real (amount) ,\n1 /Real (absoluteness) ,\n")], "0 0"),
        ];
        for (effects, painted) in others {
            let st = effects_style(effects, painted);
            assert!(!st.image_shape, "{effects:?} {painted}");
            assert!(styled(&image, &look, &st, &paints, checks).is_none(), "{effects:?} {painted}");
        }
        // A path takes the Warp over the fill that paints, and is checked against its look for it;
        // the image isn't painted by such a style, and other objects keep their look.
        let st = effects_style(&[warp], "0 1");
        assert!(st.path_warp && !st.simple && !st.stacked, "{st:?}");
        let path = square(3, Paint::None);
        let ap = styled(&path, &look, &st, &paints, checks).expect("a path takes a Warp over its fill");
        assert_eq!((ap.items.len(), ap.effects.len()), (1, 1), "{ap:?}");
        assert!(is_reshaped_path(&path, &ap) && !is_reshaped_path(&Node::group(NodeId(5), vec![]), &ap));
        let mut unseen = ap.clone();
        unseen.effects[0].visible = false;
        assert!(!is_reshaped_path(&path, &unseen), "a hidden Warp draws nothing to check");
        // On a fill, an effect that reshapes it is checked, and one that doesn't isn't.
        for (id, checked) in [("path.offsetPath", true), ("stylize.feather", false)] {
            let mut on_fill = unseen.clone();
            on_fill.items[0].effects_mut().push(vectorcraft_doc::Effect { id: id.into(), params: serde_json::json!({}), visible: true });
            assert_eq!(is_reshaped_path(&path, &on_fill), checked, "{id}");
        }
        assert!(styled(&Node::group(NodeId(5), vec![path]), &look, &st, &paints, checks).is_none());
    }

    /// An image, with an opacity mask or without, takes a style of one or several Transforms and Warps,
    /// with copies and with a Feather too, and keeps their order. It takes a Gaussian Blur before
    /// Transforms that scale evenly and a Feather, and not before others or a Warp. A path takes none of
    /// these but one Transform; `style_marker` compares one with copies with the drawn look.
    #[test]
    fn an_image_takes_transforms_and_effects_beside_them() {
        let warp = ("Adobe Deform", "1 /Int (DeformStyle) ,\n0.4 /Real (DeformValue) ,\n"); // brand-ok: the filter's name in the files
        let feather = ("Adobe Fuzzy Mask", "2 /Real (Radius) ,\n"); // brand-ok: the filter's name in the files
        let moved = ("Adobe Transform", "5 /Real (moveH_Pts) ,\n0 /Bool (transformPatterns) ,\n0 /Int (numCopies) ,\n");
        let copied = ("Adobe Transform", "5 /Real (moveH_Pts) ,\n0 /Bool (transformPatterns) ,\n3 /Int (numCopies) ,\n");
        let (gradients, patterns, names, v7_patterns) = (HashMap::new(), HashMap::new(), ShownNames::default(), HashSet::new());
        let paints = StylePaints {
            gradients: &gradients,
            patterns: &patterns,
            names: &names,
            v7_patterns: &v7_patterns,
            brushes: &[],
            kept: &[],
            taken: &[],
            sections: &HashMap::new(),
            art: &HashMap::new(),
            arrowheads: &HashMap::new(),
            copies: None,
            space: Affine::IDENTITY,
            turn: 0.0,
            framed: false,
        };
        let look = Node::group(NodeId(1), vec![square(2, Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)))]);
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(4), NodeKind::Image(Box::new(image)));
        let mut masked = image.clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::group(NodeId(7), vec![]), true)));
        let (t, w, f) = ("distort.transform", "warp.arc", "stylize.feather");
        type Filters<'a> = &'a [(&'a str, &'a str)];
        let blur = ("Adobe PSL Gaussian Blur", "3 /Real (blur) ,\n"); // brand-ok: the filter's name in the files
        let scaled =
            |v: &str| format!("0.5 /Real (scaleH_Factor) ,\n{v} /Real (scaleV_Factor) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n");
        let (halved, mirrored, narrowed) = (scaled("0.5"), scaled("-0.5"), scaled("0.75"));
        let still = format!("{narrowed}0 /Bool (transformObjects) ,\n");
        let [halved, mirrored, narrowed, still] = [&halved, &mirrored, &narrowed, &still].map(|keys| ("Adobe Transform", keys.as_str()));
        let b = "blur.gaussian";
        let cases: [(Filters, &[&str], bool); _] = [
            (&[blur, moved], &[b, t], false),
            (&[blur, copied], &[b, t], false),
            (&[blur, halved, moved], &[b, t, t], false),
            (&[feather, blur, mirrored], &[f, b, t], false),
            (&[blur, still], &[b, t], false),
            (&[narrowed, blur], &[t, b], false),
            (&[moved], &[t], true),
            (&[copied], &[t], true),
            (&[moved, copied], &[t, t], false),
            (&[feather, copied], &[f, t], false),
            (&[moved, feather], &[t, f], false),
            (&[warp, feather], &[w, f], false),
            (&[feather, warp], &[f, w], false),
            (&[warp, moved], &[w, t], false),
            (&[moved, warp], &[t, w], false),
            (&[warp, copied], &[w, t], false),
            (&[warp, warp], &[w, w], false),
            (&[copied, warp, feather, warp], &[t, w, f, w], false),
            (&[warp, blur, halved], &[w, b, t], false),
            (&[blur, moved, feather], &[b, t, f], false),
        ];
        for (effects, ids, on_a_path) in cases {
            let st = effects_style(effects, "0 0");
            assert!(st.image_shape, "{effects:?}: {st:?}");
            let checks = &mut OutlineChecks::new();
            for n in [&image, &masked] {
                let ap = styled(n, &look, &st, &paints, checks).unwrap_or_else(|| panic!("{effects:?} is not read"));
                assert_eq!(ap.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ids);
            }
            assert_eq!(styled(&square(3, Paint::None), &look, &st, &paints, checks).is_some(), on_a_path, "{effects:?} on a path");
        }
        // A blur before what VectorCraft draws before it: a Transform that scales more one way than
        // the other, and a Warp.
        let others: [Filters; 4] = [&[blur, narrowed], &[blur, moved, narrowed], &[blur, warp], &[blur, moved, warp]];
        for effects in others {
            let st = effects_style(effects, "0 0");
            assert_eq!((st.effects.len(), st.plain, st.image_shape), (effects.len(), true, false), "{effects:?}");
            assert!(styled(&image, &look, &st, &paints, &mut OutlineChecks::new()).is_none(), "{effects:?}");
        }
    }

    /// The drawn look kept for an object takes the object's opacity mask unless written masks cover it
    /// entirely. The look takes the written mask on an image's alpha channel art, if present, and
    /// puts it beside its own alpha channel.
    #[test]
    fn the_look_kept_for_an_object_takes_its_opacity_mask() {
        // GUARDS: the opacity mask of an object went with it when its drawn look was kept.
        let mask = |id: u64, nested: Option<u64>| {
            let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(id), vec![]), true);
            if let Some(nested) = nested {
                let nested = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(nested), vec![]), true);
                Arc::make_mut(&mut mask.art).extras_mut().mask = Some(Box::new(nested));
            }
            Some(Box::new(mask))
        };
        let object =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = |id: u64, own: Option<Box<vectorcraft_doc::OpacityMask>>| {
            let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(object.clone())));
            n.extras_mut().mask = own;
            n
        };
        let disabled_mask = |id| {
            let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(NodeId(id), vec![]), true);
            mask.disabled = true;
            Some(Box::new(mask))
        };
        let look_of = |member: Arc<Node>| Node::group(NodeId(1), vec![member]);
        let two_pieces = |other_mask| Node::group(NodeId(1), vec![Arc::new(image(5, mask(30, None))), Arc::new(image(6, other_mask))]);
        let pieces = || look_of(square(2, Paint::None));
        let hidden = |mut n: Node| {
            n.visible = false;
            Arc::new(n)
        };
        let clear = |mut n: Node| {
            n.opacity = 0.0;
            Arc::new(n)
        };
        // A masked image beside `other`.
        let beside = |other: Arc<Node>| Node::group(NodeId(1), vec![Arc::new(image(5, mask(30, None))), other]);
        // A masked image under a clipping path with `paint`.
        let clipped = |paint: Paint| {
            let mut n = Node::group(NodeId(1), vec![square(2, paint), Arc::new(image(5, mask(30, None)))]);
            if let NodeKind::Group { clip, .. } = &mut n.kind {
                *clip = true;
            }
            n
        };
        let black = || Paint::solid(vectorcraft_color::Color::BLACK);
        let mut path = Node::clone(&square(3, Paint::None));
        path.extras_mut().mask = mask(20, None);
        let mut compound = Node::new(NodeId(4), NodeKind::Compound { children: vec![square(3, Paint::None)], rule: FillRule::NonZero });
        compound.extras_mut().mask = mask(20, None);
        let mut group = look_of(square(3, Paint::None));
        group.extras_mut().mask = mask(20, None);
        // Images 10 and 11 have an alpha channel.
        let alpha_masked = HashSet::from([NodeId(10), NodeId(11)]);
        let cases = [
            ("a mask", image(4, mask(20, None)), pieces(), (Some(20), None)),
            ("no mask", image(4, None), pieces(), (None, None)),
            ("a mask in the look", image(4, mask(20, None)), look_of(Arc::new(image(5, mask(30, None)))), (None, None)),
            ("a mask on the look", image(4, mask(20, None)), image(5, mask(30, None)), (Some(30), None)),
            ("an alpha channel", image(10, mask(20, None)), pieces(), (None, None)),
            ("an alpha channel under a mask", image(10, mask(20, Some(21))), pieces(), (Some(21), None)),
            ("alpha in the look", image(10, mask(20, Some(21))), look_of(Arc::new(image(11, mask(30, None)))), (Some(21), None)),
            ("alpha on the look", image(10, mask(20, Some(21))), image(11, mask(30, None)), (Some(30), Some(21))),
            ("a path", path.clone(), pieces(), (Some(20), None)),
            ("a path over a masked piece", path, look_of(Arc::new(image(5, mask(30, None)))), (None, None)),
            ("a compound path", compound, pieces(), (Some(20), None)),
            ("a group", group.clone(), pieces(), (Some(20), None)),
            ("a group with one masked member", group.clone(), two_pieces(None), (Some(20), None)),
            ("a group over an alpha channel", group.clone(), look_of(Arc::new(image(11, mask(30, None)))), (Some(20), None)),
            ("a group drawn as an image with an alpha channel", group, image(11, mask(30, None)), (Some(30), Some(20))),
            ("one masked piece", image(4, mask(20, None)), two_pieces(None), (Some(20), None)),
            ("two masked pieces", image(4, mask(20, None)), two_pieces(mask(31, None)), (None, None)),
            ("a masked piece and a hidden one", image(4, mask(20, None)), beside(hidden(image(6, None))), (None, None)),
            ("a masked piece and one at no opacity", image(4, mask(20, None)), beside(clear(image(6, None))), (None, None)),
            ("a masked piece and a group of a hidden one", image(4, mask(20, None)), beside(Arc::new(look_of(hidden(image(6, None))))), (None, None)),
            ("a hidden piece alone", image(4, mask(20, None)), look_of(hidden(image(6, None))), (Some(20), None)),
            ("a hidden masked piece alone", image(4, mask(20, None)), look_of(hidden(image(6, mask(31, None)))), (None, None)),
            ("a masked piece under a clipping path", image(4, mask(20, None)), clipped(Paint::None), (None, None)),
            ("a masked piece under a painted clipping path", image(4, mask(20, None)), clipped(black()), (Some(20), None)),
            ("a disabled mask on a piece", image(4, mask(20, None)), two_pieces(disabled_mask(31)), (Some(20), None)),
            ("a disabled mask on the look", image(4, mask(20, None)), image(5, disabled_mask(30)), (Some(30), None)),
            ("a disabled mask on the image", image(4, disabled_mask(20)), pieces(), (Some(20), None)),
        ];
        for (what, object, mut look, want) in cases {
            take_object_mask(&mut look, &object, &alpha_masked);
            let own = look.extras().mask.as_deref().map(|m| &m.art);
            let nested = own.and_then(|art| art.extras().mask.as_deref()).map(|m| m.art.id.0);
            assert_eq!((own.map(|art| art.id.0), nested), want, "{what}");
        }
    }

    #[test]
    fn data_stops_at_its_end_or_a_marker_of_the_section() {
        let section = Some(("BeginTextDocument", "EndTextDocument"));
        assert_eq!(data_end(b"\n%_(a~>\n%AI11_EndTextDocument\n", section), Some(7));
        // The end split across two lines, LF or CR LF.
        assert_eq!(data_end(b"\n%_(a~\n%>\n%AI11_EndTextDocument\n", section), Some(9));
        assert_eq!(data_end(b"\r\n%_(a~\r\n%>\r\n%AI11_EndTextDocument\r\n", section), Some(11));
        assert_eq!(data_end(b"\n%_(a\n%AI11_EndTextDocument\n", section), Some(6));
        assert_eq!(data_end(b"\n%_(a\n%AI11_BeginTextDocument\n", section), Some(6));
        // Bytes that aren't UTF-8 after the marker, as the scan reads a comment.
        assert_eq!(data_end(b"\n%_(a\n%AI11_EndTextDocument \xff\n", section), Some(6));
        // Right after the key a `%` starts no marker, and an empty begin marker matches no comment.
        assert_eq!(data_end(b"%AI11_EndTextDocument\n%_(a\n", section), None);
        assert_eq!(data_end(b"\n%\n", Some(("", "EndPalette"))), None);
        assert_eq!(data_end(b"\n%AI11_EndTextDocument\n", None), None);
    }

    #[test]
    fn data_of_text_that_was_never_updated_stops_at_a_marker_of_the_section_too() {
        let section = Some(("BeginTextDocument", "EndTextDocument"));
        assert_eq!(legacy_data_end(b"\n%_(a\n%AI11_EndTextDocument\n%b\n", section), 6);
        assert_eq!(legacy_data_end(b"\n%_(a\n%AI11_BeginTextDocument\n%b\n", section), 6);
        // Its own end and the art come first.
        assert_eq!(legacy_data_end(b"\n%_(a~>\n%AI11_EndTextDocument\n", section), 7);
        assert_eq!(legacy_data_end(b"\n%_(a\n%_X=\n%AI11_EndTextDocument\n", section), 6);
        // Outside a section no comment is its marker.
        assert_eq!(legacy_data_end(b"\n%_(a\n%AI11_EndTextDocument\nb\n", None), 28);
    }

    /// Type with aligned dashes is compared with its look only where the look drew its characters at
    /// most once, draws something else and no other type, and the style paints all on one side of the
    /// characters where the look drew them.
    #[test]
    fn dashed_type_is_compared_only_with_a_look_that_can_be_told_from_it() {
        let mut slot = Node::group(NodeId(1), vec![]);
        slot.name = Some(format!("{}0", super::super::document::TEXT_SLOT));
        let black = || square(3, Paint::solid(vectorcraft_color::Color::BLACK));
        let other = Arc::new(Node { id: NodeId(4), ..slot.clone() });
        // Two items, the characters under both, between them or over both.
        let appearance = |contents_at: usize| {
            let mut a = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
            a.items.truncate(1);
            a.items.push(a.items[0].clone());
            a.set_contents_at(contents_at);
            a
        };
        for (contents_at, copies, art, characters) in [
            (0, 0, vec![black()], Some(false)),
            (0, 1, vec![black()], Some(true)),
            (2, 1, vec![black()], Some(true)),
            (1, 0, vec![black()], Some(false)),
            (1, 1, vec![black()], None),
            (0, 2, vec![black()], None),
            (0, 0, vec![black(), other], None),
            (0, 0, vec![square(3, Paint::None)], None),
        ] {
            let held = art.len();
            let look = Node::group(NodeId(2), art);
            let got = dashed_look(&slot, &look, appearance(contents_at), copies, String::new(), 1);
            let want = characters.map(|c| (slot.id, Some(look.id), c, 1));
            assert_eq!(got.map(|d| (d.slot, d.look, d.characters, d.brushed)), want, "{contents_at} {copies} {held}");
        }
        // Over an empty look, only type with an Art brush waits.
        for (brushed, waits) in [(0, false), (1, true)] {
            let got = dashed_look(&slot, &Node::group(NodeId(2), vec![]), appearance(0), 0, String::new(), brushed);
            assert_eq!(got.map(|d| (d.look, d.brushed)), waits.then_some((None, 1)));
        }
    }

    #[test]
    fn an_object_that_is_not_read_is_found_at_any_depth_of_a_look() {
        let look = Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(3), vec![square(2, Paint::None)]))]);
        let found = |id: u64| {
            let mut unread = super::super::types::UnreadMarks::default();
            unread.push(NodeId(9), vec![]);
            unread.push(NodeId(id), vec!["`Zz`".to_string()]);
            unread.any_in(&look)
        };
        assert_eq!([1, 2, 3, 4].map(found), [true, true, true, false]);
        assert!(!super::super::types::UnreadMarks::default().any_in(&look));
    }

    /// A style of `effects`, each its id and params, over no fills or strokes.
    fn moving_style(effects: &[(&str, serde_json::Value)]) -> crate::import::ai::style::ArtStyle {
        let effects = effects.iter().map(|(id, params)| vectorcraft_doc::Effect { id: (*id).into(), params: params.clone(), visible: true });
        crate::import::ai::style::ArtStyle { simple: true, effects: effects.collect(), ..Default::default() }
    }

    /// A Transform's params as they are read from a file, with Scale Strokes & Effects `strokes`.
    fn transform(scale_h: f64, scale_v: f64, rotate: f64, strokes: bool) -> (&'static str, serde_json::Value) {
        let params = serde_json::json!({
            "scaleH": scale_h, "scaleV": scale_v, "moveH": 5.0, "moveV": 0.0, "rotate": rotate, "copies": 0, "reflectX": false,
            "reflectY": false, "reference": 4, "objects": true, "patterns": false, "strokes": strokes,
        });
        ("distort.transform", params)
    }

    /// A stroke's outlines stand for it only where the effects scale the stroke as they scale the
    /// outlines, however little the scale is.
    #[test]
    fn outlines_follow_effects_that_scale_strokes_as_the_art() {
        let twist = ("distort.twist", serde_json::json!({"angle": 45.0}));
        let corners = serde_json::json!([[0.1, 0.0], [1.1, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        let still = serde_json::json!([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        let shifted = serde_json::json!([[0.1, -0.2], [1.1, -0.2], [1.1, 0.8], [0.1, 0.8]]);
        // The effects, then whether they are read over a live stroke, and over a stroke's outlines.
        for (effects, strokes, outlines) in [
            (vec![transform(95.0, 95.0, 0.0, false)], false, false),
            (vec![transform(95.0, 95.0, 0.0, true)], false, true),
            (vec![transform(95.0, 90.0, 0.0, true)], false, false),
            (vec![transform(100.0, 95.0, 0.0, true)], false, false),
            (vec![transform(-50.0, -50.0, 0.0, true)], false, true),
            (vec![transform(-50.0, 50.0, 0.0, true)], false, true),
            // At full size the width stays as it is either way.
            (vec![transform(100.0, 100.0, 30.0, false)], false, true),
            (vec![transform(-100.0, 100.0, 0.0, false)], false, true),
            (vec![transform(100.0, 100.0, 0.0, false)], true, true),
            (vec![twist.clone()], false, true),
            // Free Distort leaves a live stroke as wide, and squeezes its outlines.
            (vec![("distort.freeDistort", serde_json::json!({"corners": corners}))], true, false),
            (vec![("distort.freeDistort", serde_json::json!({"corners": still}))], true, true),
            (vec![("distort.freeDistort", serde_json::json!({"corners": shifted}))], true, true),
            // One of several effects is enough.
            (vec![transform(50.0, 50.0, 0.0, true), transform(95.0, 95.0, 0.0, false)], false, false),
            (vec![twist.clone(), transform(95.0, 95.0, 0.0, false)], false, false),
            (vec![transform(100.0, 100.0, 0.0, false), twist], false, true),
        ] {
            let moves = moves_of(&moving_style(&effects));
            assert_eq!((moves.strokes, moves.stroke_outlines), (strokes, outlines), "{effects:?}");
        }
    }

    /// A stroked member's look goes back in a group under a Transform that scales strokes, not under
    /// one that leaves them as wide, not in a brush's art, and not where the group's own drawn look
    /// has more than solid colors.
    #[test]
    fn member_looks_go_back_only_where_the_group_can_be_read_with_them() {
        let blue = || square(11, Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
        let stroke = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
        let member = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), stroke);
        let group = Node::group(NodeId(2), vec![Arc::new(member.clone())]);
        let gradient = square(12, Paint::Gradient(Box::new(vectorcraft_color::gradient::GradientPaint::new(Gradient::default()))));
        let (plain, graded) = (Node::group(NodeId(20), vec![blue()]), Node::group(NodeId(21), vec![blue(), gradient]));
        for (look, strokes, in_brush_art, back) in
            [(&plain, true, false, true), (&plain, false, false, false), (&plain, true, true, false), (&graded, true, false, false)]
        {
            let mut looks = MemberLooks::new(super::super::member_looks::MAX_WORK);
            looks.keep(&member, Node::group(NodeId(10), vec![blue()]));
            let put_back = with_member_looks(&mut looks, &group, look, &moving_style(&[transform(95.0, 95.0, 0.0, strokes)]), in_brush_art);
            let ids: Option<Vec<u64>> = put_back.map(|p| p.group.children().into_iter().flatten().map(|c| c.id.0).collect());
            assert_eq!(ids, back.then(|| vec![10]), "look {}, strokes {strokes}, brush art {in_brush_art}", look.id.0);
        }
    }

    #[test]
    fn only_outlines_without_gradients_move_alike() {
        // GUARDS: an image's pixels and a placed gradient stay behind when an effect moves the outline.
        let solid = || square(2, Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
        assert!(moves_alike(&Node::group(NodeId(1), vec![solid(), solid()]), 1));
        let gradient = square(3, Paint::Gradient(Box::new(vectorcraft_color::gradient::GradientPaint::new(Gradient::default()))));
        assert!(!moves_alike(&Node::group(NodeId(1), vec![solid(), gradient]), 1));
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Arc::new(Node::new(NodeId(4), NodeKind::Image(Box::new(image))));
        assert!(!moves_alike(&Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(5), vec![image.clone()]))]), 1));
        assert!(!outlines_only(&image));
        // A text object's slot, and a member with an opacity mask.
        let mut slot = Node::group(NodeId(6), vec![]);
        slot.name = Some(format!("{}0", super::super::document::TEXT_SLOT));
        assert!(!moves_alike(&Node::group(NodeId(1), vec![solid(), Arc::new(slot)]), 1));
        let mut masked = Node::clone(&solid());
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::group(NodeId(7), vec![]), true)));
        assert!(!moves_alike(&Node::group(NodeId(1), vec![solid(), Arc::new(masked)]), 1));
        // A member with an effect of its own.
        let mut turned = Node::clone(&solid());
        turned.appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.twist".into(),
            params: serde_json::json!({"angle": 30.0}),
            visible: true,
        });
        assert!(!moves_alike(&Node::group(NodeId(1), vec![solid(), Arc::new(turned)]), 1));
        // A member painting a pattern, whose tiles stay where they are, and a clipping group.
        let tiled = square(8, Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY });
        assert!(!moves_alike(&Node::group(NodeId(1), vec![solid(), tiled]), 1));
        let mut clipped = Node::group(NodeId(9), vec![solid(), solid()]);
        if let NodeKind::Group { clip, .. } = &mut clipped.kind {
            *clip = true;
        }
        assert!(!moves_alike(&Node::group(NodeId(1), vec![Arc::new(clipped)]), 1));
    }

    /// A gradient that a look has only on a hidden fill, or on one at 0% opacity, isn't one it draws.
    #[test]
    fn a_look_draws_no_gradient_of_a_fill_that_does_not_show() {
        use vectorcraft_color::gradient::GradientPaint;
        let sky = || Paint::Gradient(Box::new(GradientPaint { swatch: Some("Sky".into()), ..GradientPaint::new(Gradient::default()) }));
        for (visible, opacity, draws) in [(true, 1.0, true), (true, 0.5, true), (false, 1.0, false), (true, 0.0, false)] {
            let mut n = Node::clone(&square(2, sky()));
            for item in &mut n.appearance.items {
                if let AppearanceItem::Fill(f) = item {
                    (f.visible, f.opacity) = (visible, opacity);
                }
            }
            let look = Node::group(NodeId(1), vec![Arc::new(n)]);
            let (mut placed, mut shown) = (HashMap::new(), HashMap::new());
            placed_paints(&look, &mut placed, &mut HashMap::new(), false, &|_| true, &|_| true, 0);
            placed_paints(&look, &mut shown, &mut HashMap::new(), false, &|_| true, &item_shows, 0);
            assert!(placed.contains_key("Sky"), "{visible} {opacity}");
            assert_eq!(shown.contains_key("Sky"), draws, "{visible} {opacity}");
            assert_eq!(draws_opaque(&look, &HashSet::new(), false), draws, "{visible} {opacity}");
        }
    }

    #[test]
    fn an_outline_moves_with_its_effect_only_on_outlines() {
        // GUARDS: a top-level image took an effect that moves the outline, and a masked path took one
        // with no check of what its mask does.
        use crate::import::ai::style::ArtStyle;
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let style = |e| ArtStyle { effects: vec![e], ..ArtStyle::default() };
        let twist = style(effect("distort.twist", serde_json::json!({"angle": 30.0})));
        let path = square(2, Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
        assert!(moves_with(&path, &twist));
        let mut masked = Node::clone(&path);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::group(NodeId(7), vec![]), true)));
        let turned = Appearance { effects: twist.effects.clone(), ..Appearance::default() };
        assert!(moves_with(&masked, &twist) && moves_more(&masked, &turned), "checked against its look");
        assert!(!moves_more(&path, &turned), "an outline alone needs no check");
        // Twist leaves a gradient where it is placed.
        let gradient = square(3, Paint::Gradient(Box::new(vectorcraft_color::gradient::GradientPaint::new(Gradient::default()))));
        assert!(!moves_with(&Node::group(NodeId(1), vec![gradient]), &twist));
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(4), NodeKind::Image(Box::new(image)));
        let distort = style(effect("distort.freeDistort", serde_json::json!({"corners": [[0.1, 0.0], [1.1, 0.0], [1.0, 1.0], [0.0, 1.0]]})));
        assert!(!moves_with(&image, &distort));
        assert!(moves_with(&path, &distort));
    }

    /// An effect that moves a gradient has an object in a mask compared with its pages, as a Transform's
    /// copies and an uneven scale of a group do. One that moves outlines alone doesn't, nor does a shadow.
    /// Numbers stored as text and switches stored as numbers count as the effect draws them.
    #[test]
    fn objects_in_masks_are_compared_for_what_may_draw_apart() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let solid = || square(2, Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
        let graded = || square(3, Paint::Gradient(Box::new(vectorcraft_color::gradient::GradientPaint::new(Gradient::default()))));
        let group = || Arc::new(Node::group(NodeId(1), vec![solid()]));
        let moved = || effect("distort.transform", serde_json::json!({"moveH": 20.0}));
        let copied = || effect("distort.transform", serde_json::json!({"moveH": 20.0, "copies": 1}));
        let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
        let transform = |params| effect("distort.transform", params);
        let line = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
        let line = Arc::new(Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), line));
        let stroked = || Arc::new(Node::group(NodeId(1), vec![line.clone()]));
        let still = serde_json::json!({"scaleH": "100", "scaleV": "100 %", "rotate": "0", "reflectX": 0, "reflectY": 0, "moveH": 20.0});
        for (what, object, e, compared) in [
            ("a solid path moved", solid(), moved(), false),
            ("a solid path copied", solid(), copied(), true),
            ("a gradient moved", graded(), moved(), true),
            ("a gradient with a shadow", graded(), shadow(), false),
            ("a group moved", group(), moved(), false),
            ("a group widened", group(), transform(serde_json::json!({"scaleH": 200.0})), true),
            ("a group widened by text", group(), transform(serde_json::json!({"scaleH": "200"})), true),
            ("a group with objects off as 0", group(), transform(serde_json::json!({"scaleH": 200.0, "objects": 0})), false),
            ("a group with strokes on as 1", group(), transform(serde_json::json!({"scaleH": 200.0, "scaleV": 200.0, "strokes": 1})), false),
            ("a stroked group turned", stroked(), transform(serde_json::json!({"rotate": 30.0})), true),
            ("a stroked group moved, with text and 0", stroked(), transform(still), false),
            ("a group twisted by text", group(), effect("distort.twist", serde_json::json!({"angle": "30"})), false),
            ("a group twisted too far by text", group(), effect("distort.twist", serde_json::json!({"angle": "100"})), true),
            ("a group with a shadow", group(), shadow(), false),
        ] {
            let mut n = Node::clone(&object);
            n.appearance.effects = vec![e];
            assert_eq!(compared_in_mask(&n), compared, "{what}");
        }
    }

    /// A Free Distort that makes a group smaller leaves its strokes as wide, so a filled member takes
    /// a smaller share of what the group draws with the effect than without it. A patch on that
    /// member that is too large for its share with the effect, but not for the other, is a
    /// difference. Alone, the member is drawn where it is among the others. Each drawing made to find
    /// that takes what the effects make from what is left.
    #[test]
    fn a_member_is_weighed_as_the_effect_draws_it() {
        use craft_geom::{Point, SubPath};
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let solid = |r, g, b| Paint::solid(vectorcraft_color::Color::rgb(r, g, b));
        let rect = |id: u64, r: Rect, fill: Paint| Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(fill, Paint::None, 0.0));
        let line = |i: u32| {
            let x = 15.0 + 30.0 * f64::from(i);
            let path = PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x, 200.0)], false));
            Arc::new(Node::path(NodeId(10 + u64::from(i)), path, Appearance::basic(Paint::None, solid(0.0, 0.0, 0.0), 8.0)))
        };
        // Its own effect, which moves nothing, makes it a member to weigh.
        let mut member = rect(2, Rect::new(260.0, 0.0, 320.0, 60.0), solid(0.0, 0.0, 1.0));
        member.appearance.effects.push(effect("distort.transform", serde_json::json!({})));
        let group = |patch: Option<Node>| {
            let mut n = Node::group(NodeId(1), (0..8).map(line).chain([Arc::new(member.clone())]).chain(patch.map(Arc::new)).collect());
            n.appearance
                .effects
                .push(effect("distort.freeDistort", serde_json::json!({"corners": [[0.0, 0.0], [0.4, 0.0], [0.4, 0.4], [0.0, 0.4]]})));
            n
        };
        let live = group(None);
        let shared = crate::import::ai::envelope::Shared { patterns: &[], images: &std::collections::BTreeMap::new(), brushes: &[], ppi: 72.0 };
        let alike = |look: &Node| {
            let look = vectorcraft_effects::evaluate_container(None, look).expect("the group's look");
            moved_alike(&live, &look, None, NodeId(999), &shared, &mut 2, &mut Spent::default())
        };
        assert!(alike(&live));
        assert!(!alike(&group(Some(rect(3, Rect::new(280.0, 20.0, 295.0, 35.0), solid(1.0, 0.0, 0.0))))));
        // What its effects make counts for each of three drawings: with the look, and twice more to find
        // the member that inks the least. With an anchor less left than that, it doesn't draw alike.
        let look = vectorcraft_effects::evaluate_container(None, &live).expect("the group's look");
        let mut plenty = EffectWork::new(1_000_000, 1_000_000);
        let one = [&live, &look].map(|n| plenty.work_out(n).unwrap().anchors()).iter().sum::<usize>();
        assert!(one > 0);
        let left = |anchors: usize| {
            let mut spent = Spent::with_work(EffectWork::new(anchors, 1_000_000));
            let alike = moved_alike(&live, &look, None, NodeId(999), &shared, &mut 2, &mut spent);
            (alike, spent.refused, spent.work.anchors())
        };
        assert_eq!(left(3 * one), (true, false, 0));
        assert_eq!(left(3 * one - 1), (false, true, one - 1));

        let mut members = Members::of(&live, 1);
        assert_eq!(members.len(), 1);
        let among = vectorcraft_effects::evaluate_container(None, &live).expect("the effect");
        let alone = members.alone(0).expect("the member");
        assert_same_box(alone.children().and_then(|c| c.last()), among.children().and_then(|c| c.last()));
    }

    /// Do `alone` and `among` lie in the same place?
    fn assert_same_box(alone: Option<&Arc<Node>>, among: Option<&Arc<Node>>) {
        let [a, b] = [alone, among].map(|n| n.and_then(|n| n.geometric_bounds()).expect("the member"));
        let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-6), "{a:?} {b:?}");
    }

    /// A member of a group in a group, both with effects, is drawn alone where it is among the
    /// others. A Pathfinder effect takes no box beside the member: it would be one of its shapes.
    #[test]
    fn a_member_of_a_nested_group_is_moved_as_among_the_others() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let fill = || Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let disk = |id: u64, r: Rect| Arc::new(Node::path(NodeId(id), shapes::ellipse(r), fill()));
        let mut turned = Node::group(NodeId(1), vec![disk(2, Rect::new(0.0, 0.0, 100.0, 100.0)), disk(3, Rect::new(150.0, 40.0, 170.0, 60.0))]);
        turned.appearance.effects.push(effect("distort.transform", serde_json::json!({"rotate": 45.0})));
        let mut live = Node::group(NodeId(4), vec![disk(5, Rect::new(300.0, 0.0, 340.0, 40.0)), Arc::new(turned.clone())]);
        live.appearance.effects.push(effect("distort.freeDistort", serde_json::json!({"corners": [[0.0, 0.0], [0.4, 0.0], [0.4, 0.4], [0.0, 0.4]]})));

        let mut members = Members::of(&live, 3);
        assert_eq!(members.len(), 3, "the group and its members");
        let among = vectorcraft_effects::evaluate_container(None, &live).expect("the effects");
        let among = among.children().and_then(|c| c.last()).and_then(|c| c.children()).expect("the group in it");
        // What the group in it holds with member `i` alone: the group itself, the large disk, the small one.
        let mut nested = |i: usize| {
            let alone = members.alone(i).expect("a member");
            alone.children().and_then(|c| c.last()).and_then(|c| c.children()).cloned().expect("the group in it")
        };
        assert_eq!(nested(0).len(), 2);
        assert_same_box(nested(1).first(), among.first());
        assert_same_box(nested(2).first(), among.last());

        assert!(members_box(&turned).is_some());
        turned.appearance.effects.insert(0, effect("pathfinder.add", serde_json::json!({})));
        assert!(members_box(&turned).is_none());
    }

    #[test]
    fn art_the_comparison_cant_draw_is_not_comparable() {
        // GUARDS: a pattern, an image, a symbol instance or type missing from the comparison draws the
        // same on both sides, so the check passed wherever they were.
        let patterns = [vectorcraft_doc::PatternDef::new("Dots", vec![])];
        let images = std::collections::BTreeMap::new();
        let shared = crate::import::ai::envelope::Shared { patterns: &patterns, images: &images, brushes: &[], ppi: 72.0 };
        let fits = |n: &Node| drawn_whole(n, &shared, 0, &mut HashSet::new());
        let solid = || square(2, Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)));
        let tiled = |name: &str| square(3, Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY });
        assert!(fits(&Node::group(NodeId(1), vec![solid(), tiled("Dots")])));
        assert!(!fits(&Node::group(NodeId(1), vec![solid(), tiled("Lines")])));
        // Opacity masks whose art is a path, an image it has no pixels of, or a text object's slot.
        let masked = |art: Node| {
            let mut n = Node::clone(&solid());
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Node::group(NodeId(1), vec![Arc::new(n)])
        };
        assert!(fits(&masked(Node::clone(&solid()))));
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        assert!(!fits(&masked(Node::new(NodeId(4), NodeKind::Image(Box::new(image))))));
        let mut slot = Node::group(NodeId(6), vec![]);
        slot.name = Some(format!("{}0", super::super::document::TEXT_SLOT));
        assert!(!fits(&masked(slot)));
        let mut brushed = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)), 1.0);
        brushed.brush = Some("Charcoal".into());
        let mut line = Node::clone(&solid());
        line.appearance.items.push(AppearanceItem::Stroke(brushed));
        assert!(!fits(&line));
    }

    /// A stroke that shows with a brush, on the object or on a member of it, keeps the drawn look of a
    /// Rasterize effect: the brush can draw past the bounds of the stroke, and so past the pixel limits.
    #[test]
    fn rasterize_keeps_the_drawn_look_of_a_brushed_stroke() {
        let params = serde_json::json!({"resolution": 72, "useDocumentResolution": false});
        let rasterize = vectorcraft_effects::new_effect(vectorcraft_effects::RASTERIZE, &params).unwrap();
        for (brush, visible, fits) in [(None, true, true), (Some("Oval"), true, false), (Some("Oval"), false, true)] {
            let blue = Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
            let mut line = Node::clone(&square(2, blue.clone()));
            line.appearance.items.push(AppearanceItem::Stroke(StrokeLayer { brush: brush.map(Into::into), visible, ..StrokeLayer::new(blue, 1.0) }));
            let own = Appearance { effects: vec![rasterize.clone()], ..(*line.appearance).clone() };
            assert_eq!(rasterize_fits(&line, &own, 1.0), fits, "on the object: {brush:?}, shown: {visible}");
            let group = Node::group(NodeId(1), vec![Arc::new(line)]);
            let around = Appearance { effects: vec![rasterize.clone()], ..Default::default() };
            assert_eq!(rasterize_fits(&group, &around, 1.0), fits, "on a member: {brush:?}, shown: {visible}");
            let mut hidden = Node::clone(&group.children().unwrap()[0]);
            hidden.visible = false;
            let group = Node::group(NodeId(1), vec![square(3, Paint::solid(vectorcraft_color::Color::BLACK)), Arc::new(hidden)]);
            assert!(rasterize_fits(&group, &around, 1.0), "on a hidden member: {brush:?}, shown: {visible}");
        }
    }

    /// The image of a 10 × 10 pt square at 72 ppi, at the size the document draws it.
    #[test]
    fn rasterize_fits_at_the_size_the_document_draws() {
        // GUARDS: the pixels were counted at a Large Canvas file's own size, before it was scaled.
        let object = square(2, Paint::solid(vectorcraft_color::Color::BLACK));
        // The room around the art is scaled too.
        for (around, times, fits) in [(0, 1.0, true), (0, 800.0, true), (0, 801.0, false), (1, 666.0, true), (1, 667.0, false)] {
            let params = serde_json::json!({"resolution": 72, "useDocumentResolution": false, "addAround": around});
            let rasterize = vectorcraft_effects::new_effect(vectorcraft_effects::RASTERIZE, &params).unwrap();
            let appearance = Appearance { effects: vec![rasterize], ..(*object.appearance).clone() };
            assert_eq!(rasterize_fits(&object, &appearance, times), fits, "{around} pt around, {times}");
        }
    }
}
