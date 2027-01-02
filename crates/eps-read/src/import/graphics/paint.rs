use super::super::ai::{SWATCH_NAMES_SHORTENED, short_swatch_name};
use super::state::{GState, Space, Table, Tiling, Warned, process, tiling_hash};
use super::{
    Affine, Arc, CURVES_CUT, Circle, Clip, Color, Counted, DictRef, FUNCTION_OPS, FillRule, Gradient, GradientGeom, GradientKind, GradientPaint,
    GradientStop, HashSet, Interp, Key, LIMIT, Line, Live, MAX_APART, MAX_FUNCTION_VISITS, MAX_HIVAL, MAX_INKS, MAX_STITCH_STOPS, NESTED_PATTERNS,
    Node, NodeId, NodeKind, Obj, Paint, ParamCurve, ParamCurveNearest, PatternDef, Point, PsError, REGISTRATION, Rc, Rect, Res, SHADING_SAMPLES,
    Shape, Shared, UNKNOWN_FUNCTIONS, UNKNOWN_SHADINGS, Vec2, clamp_between, ps_err,
};
use vectorcraft_doc::coarse_images::NEAREST_SIZE;
use vectorcraft_doc::hit::close_open_subpaths;
use vectorcraft_doc::stroke_geometry::stretched::shown_scale;

/// Most placements a pattern is drawn for so that its images have hard pixels where they are coarse.
/// Set at yet another size, it keeps the swatch drawn nearest that size: a cell with many images set
/// at a thousand sizes would otherwise use up the memory and operations a program may take.
const MAX_PLACEMENTS: usize = 16;

#[cfg(test)]
thread_local! {
    /// How many patterns the lookups of tiling patterns on this thread compared with the pattern
    /// they looked for.
    pub(crate) static TILINGS_COMPARED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`TILINGS_COMPARED`] of this thread.
#[cfg(test)]
pub(crate) fn tilings_compared() -> u64 {
    TILINGS_COMPARED.get()
}

/// Most items read of a colour space's array: the family name and three operands.
const SPACE_ITEMS: usize = 4;

/// The memory that listing spot ink `name` takes ([`Interp::list_spot`]): both lists keep the name until
/// the program ends.
pub(crate) fn spot_bytes(name: &str) -> usize {
    2 * name.len() + std::mem::size_of::<(String, Color)>() + std::mem::size_of::<(Rc<str>, Color)>()
}

impl Interp<'_> {
    // ---------- colour ----------

    /// A colour space operand.
    pub(in super::super) fn space_of(&mut self, o: &Obj, depth: u32) -> Res<Space> {
        if depth > 4 {
            return ps_err("limitcheck", "setcolorspace");
        }
        let typecheck = || PsError::Ps("typecheck", "setcolorspace".into());
        let (family, items) = match o {
            Obj::Name(_) | Obj::Exec(_) => (self.space_text(o)?.ok_or_else(typecheck)?, vec![]),
            Obj::Array { items, .. } => {
                // Only the family and its operands are read, whatever the array's length.
                let v = items.sub(0, items.len().min(SPACE_ITEMS)).ok_or_else(typecheck)?.to_vec();
                let n = self.space_text(v.first().ok_or_else(typecheck)?)?.ok_or_else(typecheck)?;
                (n, v)
            }
            _ => return Err(typecheck()),
        };
        let arg = |i: usize| items.get(i).cloned().ok_or(PsError::Ps("rangecheck", "setcolorspace".into()));
        Ok(match &*family {
            "DeviceGray" | "CIEBasedA" | "CalGray" => Space::Gray,
            "DeviceRGB" | "CIEBasedABC" | "CalRGB" | "Lab" | "CIEBasedDEF" => Space::Rgb,
            "DeviceCMYK" | "CIEBasedDEFG" => Space::Cmyk,
            "Pattern" => Space::Pattern(match items.get(1) {
                Some(base) => Some(Rc::new(self.space_of(base, depth + 1)?)),
                None => None,
            }),
            "ICCBased" => match arg(1)? {
                Obj::Dict(d) => match d.borrow().get(&Key::name("N")).and_then(Obj::as_num) {
                    Some(1.0) => Space::Gray,
                    Some(4.0) => Space::Cmyk,
                    _ => Space::Rgb,
                },
                _ => Space::Rgb,
            },
            "Separation" | "DeviceN" => {
                let inks: Vec<Obj> = match arg(1)? {
                    Obj::Array { items, .. } => {
                        self.spend_bytes(items.len())?;
                        let is_text = |o: &&Obj| matches!(o, Obj::Name(_) | Obj::Exec(_) | Obj::Str(_) | Obj::ExecStr(_));
                        items.borrow().iter().filter(is_text).take(MAX_INKS + 1).cloned().collect()
                    }
                    o => vec![o],
                };
                // Too many inks are refused before any of their names is read.
                if inks.len() > MAX_INKS {
                    return ps_err("limitcheck", "DeviceN");
                }
                let mut names: Vec<Rc<str>> = Vec::with_capacity(inks.len());
                for ink in &inks {
                    let Some(name) = self.space_text(ink)? else { continue };
                    // As the editing data's swatches are named, which take the place of the page's.
                    match short_swatch_name(&name) {
                        Some(short) => {
                            // Made again each time the space is selected, and kept with it.
                            self.alloc(short.len())?;
                            names.push(short.into());
                            self.out.warn(SWATCH_NAMES_SHORTENED);
                        }
                        None => names.push(name),
                    }
                }
                // The space can outlive the array the names came from. Each name counts once, whatever
                // number of inks and spaces have it.
                names.iter().for_each(|n| self.hold_name(n));
                let live = Live::new(names.len() * std::mem::size_of::<Rc<str>>());
                let alt = self.space_of(&arg(2)?, depth + 1)?;
                Space::Inks { names: Rc::new(Counted::new(names, live)), alt: Rc::new(alt), tint: arg(3)? }
            }
            "Indexed" => {
                let base = self.space_of(&arg(1)?, depth + 1)?;
                let hival =
                    arg(2)?.as_num().filter(|v| (0.0..=MAX_HIVAL as f64).contains(v)).ok_or(PsError::Ps("rangecheck", "Indexed".into()))? as usize;
                let n = base.n();
                // The table is made again each time the space is selected, and every graphics state
                // kept with the space holds it: its work and its memory count.
                let table = match arg(3)? {
                    Obj::Str(s) => {
                        self.spend_bytes(s.len())?;
                        self.alloc(s.len())?;
                        let live = Live::new(s.len());
                        Counted::new(Table::Bytes(Rc::from(&*s.borrow())), live)
                    }
                    p @ Obj::Array { .. } => {
                        // An empty procedure runs no operation of its own.
                        self.spend(hival as u64 + 1)?;
                        let bytes = (hival + 1) * n * std::mem::size_of::<f64>();
                        self.alloc(bytes)?;
                        // Counted before the table is made: the procedure can make tables of its own.
                        let live = Live::new(bytes);
                        let mut t = Vec::with_capacity((hival + 1) * n);
                        for i in 0..=hival {
                            self.push(Obj::Int(i as i64))?;
                            self.call(p.clone())?;
                            let mut c = vec![0.0; n];
                            for slot in c.iter_mut().rev() {
                                *slot = self.pop_num()?;
                            }
                            t.extend(c);
                        }
                        Counted::new(Table::Nums(t.into()), live)
                    }
                    _ => return ps_err("typecheck", "Indexed"),
                };
                Space::Indexed { base: Rc::new(base), table: Rc::new(table), hival }
            }
            _ => return ps_err("undefined", &family),
        })
    }

    /// The text of `o`, a colour space's family or one of its inks. A long name is read whole and
    /// a string's text is copied each time the space is selected, so both count first.
    fn space_text(&mut self, o: &Obj) -> Res<Option<Rc<str>>> {
        match o {
            Obj::Name(n) | Obj::Exec(n) => self.spend_bytes(n.len())?,
            Obj::Str(s) | Obj::ExecStr(s) => {
                self.spend_bytes(s.len())?;
                // The text is a copy of the string (a bigger one when bytes are replaced).
                self.alloc(s.len().saturating_mul(3))?;
            }
            _ => {}
        }
        Ok(o.text())
    }

    pub(super) fn set_space(&mut self, o: Obj) -> Res {
        let space = self.space_of(&o, 0)?;
        let comps = space.initial();
        self.g.space = Rc::new(space);
        self.g.space_obj = o;
        self.set_comps(comps)
    }

    /// Set the colour to `comps` in the current space.
    pub(super) fn set_comps(&mut self, comps: Vec<f64>) -> Res {
        let space = self.g.space.clone();
        (self.g.mesh, self.g.shading) = (None, None);
        let paint = self.paint_of(&space, &comps)?;
        self.g.set_paint(paint);
        self.g.comps = comps;
        Ok(())
    }

    /// Set a process colour, its space with it.
    pub(super) fn set_process(&mut self, space: Space, name: &str, comps: Vec<f64>) -> Res {
        self.g.space = Rc::new(space);
        self.g.space_obj = Obj::name(name);
        self.set_comps(comps)
    }

    /// The paint of colour `comps` in `space`: a spot ink links to its swatch at the tint.
    pub fn paint_of(&mut self, space: &Space, comps: &[f64]) -> Res<Paint> {
        Ok(match space {
            Space::Inks { names, alt, tint } => {
                let t = comps.first().copied().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                match names.as_slice() {
                    [one] if &**one == "None" => Paint::None,
                    [one] if &**one == "All" => {
                        Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0).tinted(t), swatch: Some(REGISTRATION.into()), tint: t }
                    }
                    [one] => {
                        self.spend_bytes(one.len())?;
                        let full = match self.spot_color(one) {
                            Some(c) => c,
                            None => {
                                let c = self.tint_color(alt, tint, &[1.0])?;
                                self.alloc(spot_bytes(one))?;
                                self.list_spot(one, c);
                                c
                            }
                        };
                        Paint::Solid { color: full.tinted(t), swatch: Some(one.to_string()), tint: t }
                    }
                    _ => Paint::solid(self.tint_color(alt, tint, comps)?),
                }
            }
            Space::Indexed { base, table, hival } => {
                let mut c = vec![0.0; base.n()];
                table.read(comps.first().copied().unwrap_or(0.0), *hival, &mut c).ok_or(PsError::Ps("rangecheck", "setcolor".into()))?;
                // The base may be inks (PLRM 3rd ed., §4.8.4), whose color comes from their tint transform.
                self.paint_of(base, &c)?
            }
            Space::Pattern(_) => Paint::None,
            s => Paint::solid(process(s, comps).unwrap_or(Color::BLACK)),
        })
    }

    /// The color at full tint of spot ink `name`, when the art used it already.
    pub fn spot_color(&self, name: &str) -> Option<Color> {
        self.out.spot_colors.get(name).copied()
    }

    /// List spot ink `name`, of `color` at full tint, among those the art uses. A color listed for
    /// it already stays: its tint transform may use the ink itself. The caller counts what that takes
    /// ([`spot_bytes`]) first.
    pub fn list_spot(&mut self, name: &Rc<str>, color: Color) {
        self.out.spots.push((name.to_string(), color));
        self.out.spot_colors.entry(name.clone()).or_insert(color);
    }

    /// Count `bytes` that a paint or a type style takes ([`super::paint_bytes`]) in the art drawn.
    /// Most take none, and are drawn also when an image left out has used up the memory.
    pub fn keep(&mut self, bytes: usize) -> Res {
        if bytes == 0 { Ok(()) } else { self.alloc(bytes) }
    }

    /// The alternate colour of inks at `comps`, through the tint transform.
    pub fn tint_color(&mut self, alt: &Space, tint: &Obj, comps: &[f64]) -> Res<Color> {
        let base = self.stack.len();
        for c in comps {
            self.push_num(*c)?;
        }
        self.call(tint.clone())?;
        let n = alt.n();
        let at = self.stack.len().checked_sub(n).filter(|a| *a >= base).ok_or(PsError::Ps("stackunderflow", "tint transform".into()))?;
        let v: Vec<f64> = self.stack.split_off(at).iter().map(|o| o.as_num().unwrap_or(0.0)).collect();
        self.stack.truncate(base);
        Ok(process(alt, &v).unwrap_or(Color::BLACK))
    }

    /// The current colour as grey, RGB or CMYK components (`currentgray` …).
    pub(super) fn current_rgb(&self) -> [f32; 3] {
        self.g.paint.color().map_or([0.0; 3], |c| c.to_rgb_uncalibrated())
    }

    /// `setcolor` in a pattern space: the pattern operand, and before it an uncoloured
    /// pattern's colour in the underlying space.
    pub(super) fn set_pattern(&mut self, base: Option<Rc<Space>>) -> Res {
        let Obj::Dict(d) = self.pop()? else { return ps_err("typecheck", "") };
        let uncoloured = d.borrow().get(&Key::name("PaintType")).and_then(Obj::as_num) == Some(2.0);
        let under = match base.filter(|_| uncoloured) {
            Some(base) => {
                let mut c = vec![0.0; base.n()];
                for slot in c.iter_mut().rev() {
                    *slot = self.pop_num()?;
                }
                Some(self.paint_of(&base, &c)?)
            }
            None => None,
        };
        (self.g.mesh, self.g.shading) = (None, None);
        let paint = self.pattern_paint(&d, under)?;
        self.g.set_paint(paint);
        Ok(())
    }

    /// A pattern colour: a shading pattern's gradient, a tiling pattern's swatch (`under`: the
    /// colour an uncoloured one paints in).
    fn pattern_paint(&mut self, d: &DictRef, under: Option<Paint>) -> Res<Paint> {
        let kind = d.borrow().get(&Key::name("PatternType")).and_then(Obj::as_num);
        let sh = d.borrow().get(&Key::name("Shading")).cloned();
        let m = d.borrow().get(&Key::name("VCMatrix")).and_then(|o| o.items().and_then(|i| crate::import::interp::matrix_of(&i.borrow())));
        // Pattern space → the document.
        let m = self.out.page * m.unwrap_or(self.g.ctm);
        match (kind, sh) {
            (Some(2.0), Some(Obj::Dict(sh))) if is_mesh(&sh) => {
                self.g.mesh = Some((sh, m));
                Ok(Paint::None)
            }
            (Some(2.0), Some(Obj::Dict(sh))) => {
                let Some(mut g) = self.gradient(&sh, m)? else { return Ok(Paint::None) };
                self.spend_numbers(&sh, &EXTENT_ARRAYS)?;
                let ends = ends_of(&sh);
                if !self.paint_background(&sh, &ends, &mut g)? {
                    self.g.shading = Some((ends, m));
                }
                Ok(Paint::Gradient(Box::new(g)))
            }
            (Some(2.0), _) => ps_err("typecheck", "Shading"),
            _ => self.tiling(d, under, m),
        }
    }

    /// Warns when a pattern uses the swatch of its nearest size.
    fn warn_nearest_size(&mut self, fallback: bool) {
        if fallback {
            self.out.warn(NEAREST_SIZE);
        }
    }

    /// A tiling pattern as a pattern swatch (made the first time): its `PaintProc` drawn in
    /// pattern space, one cell of `XStep` × `YStep` from the corner of its `BBox`; `m` maps pattern
    /// space onto the document.
    fn tiling(&mut self, d: &DictRef, under: Option<Paint>, m: Affine) -> Res<Paint> {
        self.spend_numbers(d, &["BBox"])?;
        let get = |k: &str| d.borrow().get(&Key::name(k)).cloned();
        let bbox: Vec<f64> = get("BBox").and_then(|o| o.items().map(|i| i.borrow().iter().filter_map(Obj::as_num).collect())).unwrap_or_default();
        let [x0, y0, x1, y1] = bbox[..] else { return ps_err("rangecheck", "BBox") };
        let step = |k: &str| get(k).and_then(|o| o.as_num()).map(f64::abs).filter(|v| v.is_finite() && *v > 1e-9 && *v < LIMIT);
        let (Some(xs), Some(ys)) = (step("XStep"), step("YStep")) else { return ps_err("rangecheck", "XStep") };
        let tile = Rect::from_origin_size((x0.min(x1), y0.min(y1)), (xs, ys));
        let xf = m * Affine::translate(tile.origin().to_vec2());
        let proc = get("PaintProc").ok_or(PsError::Ps("undefined", "PaintProc".into()))?;
        let key = proc.items().cloned().ok_or(PsError::Ps("typecheck", "PaintProc".into()))?;
        let hash = tiling_hash(&key, tile, under.as_ref());
        let enlarged = self.out.enlarged;
        let shown = shown_scale(enlarged, m);
        // Images in the cell are measured as this use of the pattern draws them. When no swatch of
        // the pattern has the same ones drawn with hard pixels, or its lines drawn for this size, it
        // gets another swatch.
        let around = self.out.cell;
        let cell = around * m;
        // Another swatch of the pattern, the one drawn nearest this size, how many placements the
        // pattern is listed for, and how many images the lookup measured.
        let (mut other, mut nearest, mut listed, mut measured) = (None, f64::INFINITY, 0usize, 0u64);
        let made = self.out.tilings.get(&hash).and_then(|list| {
            list.iter().find(|t| {
                #[cfg(test)]
                TILINGS_COMPARED.set(TILINGS_COMPARED.get().saturating_add(1));
                if !(t.proc.same(&key) && t.tile == tile && t.under == under) {
                    return false;
                }
                measured = measured.saturating_add(t.images.sizes.count() as u64);
                listed += 1;
                let apart = (t.cell.determinant() / cell.determinant()).abs().ln().abs();
                if other.is_none() || apart < nearest {
                    (other, nearest) = (Some(*t), apart);
                }
                t.size.is_none_or(|s| s == shown) && t.same_pixels(cell)
            })
        });
        let deepest = self.out.apart >= MAX_APART;
        let keep = |t: &Tiling| (t.name.clone(), t.images.clone(), t.size, t.cost);
        // Nested too deep to draw another, listed for as many placements as it can be, or too
        // costly to draw again, the pattern keeps that swatch.
        let costly = |t: &&Tiling| self.out.half_drawn() || !self.affords(t.cost);
        let fallback = made.is_none();
        let made = made.or(other.filter(|t| deepest || listed >= MAX_PLACEMENTS || costly(t))).map(keep);
        let other = other.map(keep);
        self.spend(measured)?;
        if let Some((name, images, size, _)) = made {
            self.warn_nearest_size(fallback);
            self.out.images.add(&images, m);
            self.out.sized |= size.is_some();
            return Ok(Paint::Pattern { pattern: name, xf });
        }
        if deepest {
            self.out.warn(NESTED_PATTERNS);
            return Ok(Paint::solid(Color::gray(0.5)));
        }
        // Where the pattern is listed, it is with a copy of the paint an uncolored one paints in.
        let under_bytes = under.as_ref().map_or(0, super::paint_bytes);
        // Drawn again, the cell leaves the stacks as they were: a pattern with one swatch runs its
        // `PaintProc` only once.
        let stacks = if other.is_some() {
            self.spend_bytes(self.stack.len() + self.dicts.len() + self.glyph_dicts.len())?;
            Some((self.stack.clone(), self.dicts.clone(), self.glyph_dicts.clone()))
        } else {
            None
        };
        let (depth, before) = (self.depth, self.used());
        let peak_around = std::mem::replace(&mut self.peak, before.0);
        let paint = under.clone();
        self.out.enlarged = shown;
        let sized_around = std::mem::take(&mut self.out.sized);
        self.out.cell = cell;
        let images_around = std::mem::take(&mut self.out.images);
        let warned_around = self.out.swap_warnings(Warned::default());
        // Drawn again, the cell may cost more than it did before: it leaves the program half of
        // what it may use.
        let sparing = self.sparing;
        self.sparing |= other.is_some();
        let (saves, mark) = (self.open_saves(), self.out.mark());
        // Nor does it restore a `save` the program made before it.
        let kept_saves = self.kept_saves;
        if other.is_some() {
            self.kept_saves = saves;
        }
        let art = self.draw_apart(Rect::new(x0, y0, x1, y1).abs(), |it| {
            if let Some(p) = paint {
                it.g.set_paint(p);
            }
            it.push(Obj::Dict(d.clone()))?;
            it.call(proc)?;
            // What its last operator made the program hold is within that half too.
            if it.sparing { it.tick() } else { Ok(()) }
        });
        self.out.enlarged = enlarged;
        let size = self.out.sized.then_some(shown);
        self.out.sized |= sized_around;
        (self.sparing, self.kept_saves) = (sparing, kept_saves);
        self.out.cell = around;
        let images = std::mem::replace(&mut self.out.images, images_around);
        let warned = self.out.swap_warnings(warned_around);
        // Drawing the cell takes the most memory it had at one time, not only what it still has.
        let drawn = (self.peak.saturating_sub(before.0), self.used().1.saturating_sub(before.1));
        self.peak = self.peak.max(peak_around);
        if let Some((name, first, first_size, cost)) = other {
            // A `PaintProc` that draws once only (it reads a file that is at or near its end now,
            // say), reaches a limit or ends the page leaves the pattern the swatch it has. So does
            // one that would leave the file less than half of the art it may draw.
            let failed = match &art {
                Ok(art) => art.is_empty() || !images.as_whole_as(&first) || self.out.half_drawn(),
                Err(_) => true,
            };
            if let Some((stack, dicts, glyph_dicts)) = stacks {
                (self.stack, self.dicts, self.glyph_dicts) = (stack, dicts, glyph_dicts);
            }
            if failed {
                if art.is_err() {
                    self.depth = depth;
                    self.fault = None;
                }
                // After one that reached a limit no pattern is drawn again: `affords` is false.
                if matches!(art, Err(PsError::Limit(_))) {
                    self.spend_half();
                }
                // What the cell changed since a `save` it left open goes with its art.
                self.undo_saves(saves);
                self.out.take_back(mark, &warned);
                // The swatch was drawn for another size.
                self.out.warn(NEAREST_SIZE);
                self.out.images.add(&first, m);
                self.out.sized |= first_size.is_some();
                // The next use at this size finds the swatch without drawing the cell.
                let size = first_size.map(|_| shown);
                self.keep(under_bytes)?;
                let kept = Tiling { proc: key, tile, under, cell, images: first, size, cost, name: name.clone() };
                self.out.list_tiling(hash, kept);
                return Ok(Paint::Pattern { pattern: name, xf });
            }
            // A `save` the cell left open went from the stack with the rest of what it left there.
            self.forget_saves(saves);
            // The colors of the cell count once toward the document's color mode.
            self.out.count_colors_once(mark);
        }
        self.out.add_warnings(&warned);
        let art = art?;
        self.out.images.add(&images, m);
        if art.is_empty() {
            return Ok(Paint::None);
        }
        // A cell with a NaN corner equals no cell, so the lookup above could never find it.
        let listed = !tile.is_nan();
        if listed {
            self.keep(under_bytes)?;
        }
        // The document gets its patterns only here, so the n made so far are Pattern 1 to
        // Pattern n.
        let name = format!("Pattern {}", self.out.doc.patterns.len() + 1);
        let mut def = PatternDef::new(&name, art);
        def.tile = tile;
        self.out.add_pattern(def, mark, &warned);
        if listed {
            let made = Tiling { proc: key, tile, under, cell, images, size, cost: drawn, name: name.clone() };
            self.out.list_tiling(hash, made);
        }
        Ok(Paint::Pattern { pattern: name, xf })
    }

    /// The art `draw` draws on its own, in its own space (user space is the document's, the page
    /// `frame`), from a fresh graphics state with the current font: a pattern's cell, a glyph.
    pub fn draw_apart(&mut self, frame: Rect, draw: impl FnOnce(&mut Self) -> Res) -> Res<Vec<Arc<Node>>> {
        let fresh = GState { font: self.g.font.clone(), ..GState::default() };
        let g = std::mem::replace(&mut self.g, fresh);
        let saved = std::mem::take(&mut self.saved);
        let drawn = std::mem::take(&mut self.out.drawn);
        let page = std::mem::replace(&mut self.out.page, Affine::IDENTITY);
        let frame = std::mem::replace(&mut self.out.frame, frame);
        let merge = self.out.merge.take();
        let (last_clip, repeated) = (self.out.last_clip.take(), self.out.repeated.take());
        // It shares no clip at a gradient's ends with the art around it.
        let ends = self.out.ends.take();
        // The art isn't in the groups open around it.
        let groups = std::mem::take(&mut self.out.groups);
        let too_deep = std::mem::take(&mut self.out.too_deep);
        self.out.apart += 1;
        let r = draw(self);
        self.out.apart -= 1;
        let art = std::mem::replace(&mut self.out.drawn, drawn);
        (self.out.page, self.out.frame, self.out.merge) = (page, frame, merge);
        (self.out.groups, self.out.too_deep) = (groups, too_deep);
        (self.out.last_clip, self.out.repeated) = (last_clip, repeated);
        self.out.ends = ends;
        (self.g, self.saved) = (g, saved);
        r?;
        let mut nodes = vectorcraft_doc::clipnest::nest(&mut self.out.doc, art);
        if !self.out.shadings.is_empty() {
            collapse(&mut nodes, &self.out.shadings);
        }
        Ok(nodes)
    }

    /// Gives `g`, the gradient of shading pattern `sh`, the shading's `Background` past the ends it
    /// doesn't extend at, as stops (PLRM 3rd ed. §4.9.3: a pattern paints it before the shading).
    /// Whether it did: `g` then paints everything. Not for a radial one whose circles don't hold one
    /// another. `ends`: the shading's entries [`ends_of`] copies.
    fn paint_background(&mut self, sh: &DictRef, ends: &DictRef, g: &mut GradientPaint) -> Res<bool> {
        self.spend_numbers(sh, &["Background"])?;
        let get = |k: &str| sh.borrow().get(&Key::name(k)).cloned();
        let item = |k: &str, i: usize| ends.borrow().get(&Key::name(k)).and_then(|o| o.items().and_then(|v| v.get(i)));
        let extends = |i: usize| matches!(item("Extend", i), Some(Obj::Bool(true)));
        let numbers = |o: Obj| o.items().and_then(|v| v.borrow().iter().map(Obj::as_num).collect::<Option<Vec<f64>>>());
        let comps = get("Background").and_then(numbers).unwrap_or_default();
        let (before, after) = (!extends(0), !extends(1));
        let Some(geom) = g.geom.as_mut().filter(|geom| geom.start.distance(geom.end) > 1e-9) else { return Ok(false) };
        if comps.is_empty() || !(before || after) {
            return Ok(false);
        }
        // The stops of a radial one run from its smaller circle outwards. The start of an axial one
        // is an end like the other.
        let radial = get("ShadingType").and_then(|o| o.as_num()) == Some(3.0);
        let (inner, outer) = if radial {
            let c = |i: usize| item("Coords", i).and_then(|o| o.as_num()).unwrap_or(0.0);
            let (r0, r1) = (c(2).max(0.0), c(5).max(0.0));
            // Past this the focal point isn't where the circles' cone ends.
            let held = Point::new(c(0), c(1)).distance(Point::new(c(3), c(4))) <= HELD * (r1 - r0).abs();
            if g.gradient.kind != GradientKind::Radial || !held {
                return Ok(false);
            }
            if r0 > r1 { (after, before) } else { (before, after) }
        } else {
            (before, after)
        };
        let space = self.space_of(&get("ColorSpace").ok_or(PsError::Ps("undefined", "ColorSpace".into()))?, 0)?;
        // One that isn't a color of the shading's space is left out.
        if comps.len() != space.n() {
            return Ok(false);
        }
        // Nothing a tint transform does for it stays, whether it gives a color or fails.
        let mut spare = self.out.curve_budget;
        let paint = self.on_spare(&mut spare, |it| it.paint_of(&space, &comps));
        self.out.curve_budget = spare;
        let Some(Paint::Solid { color, swatch, tint }) = paint else { return Ok(false) };
        let stop = |offset: f32| GradientStop { swatch: swatch.clone(), tint, ..GradientStop::new(offset, color) };
        // The gradient runs on past those ends in the background, a hard color change at each. A
        // radial one has room for it inside its smaller circle, and grows about its focal point.
        let lead = if inner && !radial { PAST } else { 0.0 };
        let tail = if outer { PAST } else { 0.0 };
        let whole = 1.0 + lead + tail;
        if radial {
            let tip = geom.focal_point();
            (geom.start, geom.end) = (tip + (geom.start - tip) * whole, tip + (geom.end - tip) * whole);
        } else {
            let along = geom.end - geom.start;
            (geom.start, geom.end) = (geom.start - along * lead, geom.end + along * tail);
        }
        let stops = &mut g.gradient.stops;
        for s in stops.iter_mut() {
            s.offset = ((f64::from(s.offset) + lead) / whole) as f32;
        }
        if inner && let Some(first) = stops.first().map(|s| s.offset).filter(|o| *o > 0.0) {
            stops.splice(0..0, [stop(0.0), stop(first)]);
        }
        if outer && let Some(last) = stops.last().map(|s| s.offset) {
            stops.extend([stop(last), stop(1.0)]);
        }
        Ok(true)
    }

    /// An axial or radial shading as a gradient, `m` mapping its space onto the document. What it
    /// takes counts only while it is made: the caller counts it for as long as it keeps it.
    pub(super) fn gradient(&mut self, sh: &DictRef, m: Affine) -> Res<Option<GradientPaint>> {
        let mut names = 0;
        let g = self.make_gradient(sh, m, &mut names);
        self.unalloc(names);
        g
    }

    /// [`Self::gradient`], which counts the names of the inks of its stops as it copies them and adds
    /// the bytes counted to `names`.
    fn make_gradient(&mut self, sh: &DictRef, m: Affine, names: &mut usize) -> Res<Option<GradientPaint>> {
        let get = |k: &str| sh.borrow().get(&Key::name(k)).cloned();
        let kind = get("ShadingType").and_then(|o| o.as_num()).unwrap_or(0.0);
        if !is_gradient(sh) {
            self.out.warn(UNKNOWN_SHADINGS);
            return Ok(None);
        }
        let space = self.space_of(&get("ColorSpace").ok_or(PsError::Ps("undefined", "ColorSpace".into()))?, 0)?;
        self.spend_numbers(sh, &["Coords", "Domain"])?;
        let nums = |o: Option<Obj>| -> Vec<f64> {
            o.and_then(|o| o.items().map(|i| i.borrow().iter().filter_map(Obj::as_num).collect())).unwrap_or_default()
        };
        let coords = nums(get("Coords"));
        let domain = nums(get("Domain"));
        let (d0, d1) = (domain.first().copied().unwrap_or(0.0), domain.get(1).copied().unwrap_or(1.0));
        let f = get("Function").ok_or(PsError::Ps("undefined", "Function".into()))?;
        // Where the colour changes: the ends, and the bounds of stitched linear functions (unless
        // there are too many).
        let mut visits = 0;
        let points = linear_points(&f, 0, &mut visits).filter(|p| p.len() <= MAX_STITCH_STOPS);
        // A sampled function is continuous: no hard colour changes at its samples.
        let stitched =
            points.is_some() && !matches!(&f, Obj::Dict(d) if d.borrow().get(&Key::name("FunctionType")).and_then(Obj::as_num) == Some(0.0));
        let sampled_at_bends = points.is_some();
        let ts: Vec<f64> = match points {
            Some(mut pts) => {
                pts.retain(|t| (d0.min(d1)..=d0.max(d1)).contains(t));
                pts.iter().map(|t| if d1 != d0 { (t - d0) / (d1 - d0) } else { 0.0 }).chain([0.0, 1.0]).collect()
            }
            None => (0..=SHADING_SAMPLES).map(|i| i as f64 / SHADING_SAMPLES as f64).collect(),
        };
        let mut ts = ts;
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let radial = kind == 3.0;
        let c = |i: usize| coords.get(i).copied().unwrap_or(0.0);
        // The circles of a radial shading (`[x0 y0 r0 x1 y1 r1]`); an axial one is `[x0 y0 x1 y1]`,
        // of which only the start `c0` is read here.
        let (r0, r1) = (c(2).max(0.0), c(5).max(0.0));
        let (c0, c1) = (Point::new(c(0), c(1)), Point::new(c(3), c(4)));
        // Circles on a narrow cone whose tip the shading paints: a linear gradient along it.
        let extend = |i: usize| matches!(get("Extend").as_ref().and_then(Obj::items).and_then(|e| e.get(i)), Some(Obj::Bool(true)));
        let cone = if radial { GradientGeom::along_cone((c0, r0), (c1, r1), [extend(0), extend(1)]) } else { None };
        let radial = radial && cone.is_none();
        let decreasing = radial && r0 > r1;
        let (inner_c, inner_r, outer_c, outer_r) = if decreasing { (c1, r1, c0, r0) } else { (c0, r0, c1, r1) };
        let outer_r_safe = outer_r.max(1e-6);
        let mut stops = Vec::with_capacity(ts.len());
        let stop = |paint: Paint, offset: f64| match paint {
            Paint::Solid { color, swatch, tint } => GradientStop { swatch, tint, ..GradientStop::new(offset as f32, color) },
            _ => GradientStop::new(offset as f32, Color::BLACK),
        };
        // Relative to the outer radius: an inner radius shifts the stops outwards.
        let offset_of = |t: f64| if radial { (r0 + (r1 - r0) * t) / outer_r_safe } else { t };
        // The tint transform of two inks or more need not be linear, so their colour can curve
        // where the function is straight. (One ink's colour is a tint of it, which is straight.)
        let curves = sampled_at_bends && matches!(&space, Space::Inks { names, .. } if names.len() > 1);
        // Fewest steps such a stretch between two points is sampled in, fewer with many stretches.
        let least = (MAX_STITCH_STOPS / ts.len()).clamp(4, SHADING_SAMPLES);
        // The last point, and the colour from it on.
        let mut last: Option<(f64, Color)> = None;
        for t in ts {
            let after = stop(self.function_paint(&f, &space, d0 + (d1 - d0) * t)?, offset_of(t));
            // At a bound of a stitched function the pieces need not meet (a hard colour change):
            // the colour just before the bound is a stop at the same offset, ahead of the one
            // after it.
            let before = if stitched && t > 0.0 && t < 1.0 {
                Some(stop(self.function_paint(&f, &space, d0 + (d1 - d0) * (t - 1e-9))?, offset_of(t))).filter(|b| b.color != after.color)
            } else {
                None
            };
            if let Some((from, color)) = last.filter(|_| curves) {
                let to = before.as_ref().unwrap_or(&after).color;
                let steps = least.max(((t - from) * SHADING_SAMPLES as f64).ceil() as usize);
                let share = |i: usize| i as f64 / steps as f64;
                let at = |i: usize| from + (t - from) * share(i);
                // These are extra evaluations, so nothing the tint transform does in one is kept, for
                // the next one either.
                let mut spare = self.out.curve_budget;
                let between: Option<Vec<_>> = (1..steps)
                    .map(|i| {
                        let paint = self.on_spare(&mut spare, |it| it.function_paint(&f, &space, d0 + (d1 - d0) * at(i)))?;
                        Some(stop(paint, offset_of(at(i))))
                    })
                    .collect();
                self.out.curve_budget = spare;
                match between {
                    Some(between) => {
                        // Colours that are the mix of the ends' need no stops.
                        if !(1..steps).zip(&between).all(|(i, s)| is_mix(&s.color, &color, &to, share(i) as f32)) {
                            stops.extend(between);
                        }
                    }
                    None => self.out.warn(CURVES_CUT),
                }
            }
            last = Some((t, after.color));
            // Each stop has a copy of its ink's name. (Those between two stops have none.)
            let kept = stops.len();
            stops.extend(before);
            stops.push(after);
            let copied = super::state::stop_names(stops.get(kept..).unwrap_or_default());
            self.keep(copied)?;
            *names += copied;
        }
        // A decreasing shading (`r0 > r1`) has its end at the inner circle: its stops, the pairs at
        // hard color changes included, are turned around to run outwards.
        if decreasing {
            stops.reverse();
        }
        let (gk, geom) = if radial {
            // The outer circle is the extent. When the inner circle is off its center, the focal
            // point is the apex of the cone the circles lie on (where the radius reaches 0), so
            // the level circle at `inner_r / outer_r` lands on the inner circle.
            let apex = if outer_r - inner_r > 1e-6 { inner_c + (inner_c - outer_c) * (inner_r / (outer_r - inner_r)) } else { inner_c };
            let mut geom = GradientGeom { start: outer_c, end: outer_c + Vec2::new(outer_r_safe, 0.0), aspect: 1.0, focal: None };
            geom.set_focal(Some(apex));
            geom.transform(m, GradientKind::Radial);
            (GradientKind::Radial, geom)
        } else if let Some(mut geom) = cone {
            geom.transform(m, GradientKind::Linear);
            (GradientKind::Linear, geom)
        } else {
            // Its lines of one color are square to its axis in its own space, not after an uneven scale.
            let mut geom = GradientGeom { start: c0, end: Point::new(c(2), c(3)), aspect: 1.0, focal: None };
            geom.transform(m, GradientKind::Linear);
            (GradientKind::Linear, geom)
        };
        let mut g = GradientPaint::new(Gradient::new(gk, stops));
        g.geom = Some(geom);
        Ok(Some(g))
    }

    /// The paint in `space` that function `f` of one input gives at `x`.
    fn function_paint(&mut self, f: &Obj, space: &Space, x: f64) -> Res<Paint> {
        let comps = self.eval(f, &[x], 0)?;
        self.paint_of(space, &comps)
    }

    /// A function (types 0, 2 and 3; an array of them, one per component) at `x` (types 2 and 3
    /// take one input).
    pub fn eval(&mut self, f: &Obj, x: &[f64], depth: u32) -> Res<Vec<f64>> {
        self.eval_inner(f, x, depth, &mut 0)
    }

    /// [`Self::eval`], with `visits` (shared by the whole recursion, incremented on every call)
    /// counting the functions visited against [`MAX_FUNCTION_VISITS`], as [`linear_points`] counts
    /// its nodes. The depth limit alone stops a function that refers to itself, but not one that
    /// fans out through shared arrays: when four levels of arrays each have 100 entries that all
    /// refer to the same array of the level below (at the last level, the same function), one
    /// evaluation would visit 101,010,101 functions. Each function visited also counts
    /// [`FUNCTION_OPS`] against the operation budget.
    fn eval_inner(&mut self, f: &Obj, x: &[f64], depth: u32, visits: &mut usize) -> Res<Vec<f64>> {
        *visits += 1;
        if depth > 8 || *visits > MAX_FUNCTION_VISITS {
            return ps_err("limitcheck", "Function");
        }
        self.spend(FUNCTION_OPS)?;
        let d = match f {
            Obj::Dict(d) => d.clone(),
            Obj::Array { items, .. } => {
                // Each entry is at least one more function: an array with more entries than the
                // visits left raises `limitcheck` before it is copied.
                if items.len() > MAX_FUNCTION_VISITS - *visits {
                    return ps_err("limitcheck", "Function");
                }
                let fs = items.to_vec();
                let mut out = vec![];
                for g in &fs {
                    out.extend(self.eval_inner(g, x, depth + 1, visits)?.first().copied());
                }
                return Ok(out);
            }
            _ => return ps_err("typecheck", "Function"),
        };
        let get = |k: &str| d.borrow().get(&Key::name(k)).cloned();
        let kind = get("FunctionType").and_then(|o| o.as_num());
        // Each evaluation reads the arrays of the function's type, whatever their length.
        let read: &[&str] = match kind {
            Some(0.0) => &["Domain", "Range", "Size", "Encode", "Decode"],
            Some(2.0) => &["Domain", "C0", "C1"],
            Some(3.0) => &["Domain", "Bounds", "Encode"],
            _ => &["Domain", "Range"],
        };
        self.spend_numbers(&d, read)?;
        let nums = |o: Option<Obj>| -> Vec<f64> {
            o.and_then(|o| o.items().map(|i| i.borrow().iter().filter_map(Obj::as_num).collect())).unwrap_or_default()
        };
        let domain = nums(get("Domain"));
        let t = x.first().copied().unwrap_or(0.0);
        let t = match domain.as_slice() {
            [a, b, ..] => clamp_between(t, *a, *b),
            _ => t,
        };
        match kind {
            Some(0.0) => self.sampled(&d, x),
            Some(2.0) => {
                let c0 = nums(get("C0"));
                let c1 = nums(get("C1"));
                let (c0, c1) = (if c0.is_empty() { vec![0.0] } else { c0 }, if c1.is_empty() { vec![1.0] } else { c1 });
                let n = get("N").and_then(|o| o.as_num()).unwrap_or(1.0);
                let x = t.max(0.0).powf(n);
                Ok(c0.iter().zip(&c1).map(|(a, b)| a + x * (b - a)).collect())
            }
            Some(3.0) => {
                // Read the pieces through the borrow and clone only the one we recurse into: a
                // `Functions` array of millions (shared, or reached again through a cycle) must
                // not be copied on every call and at every live recursion level.
                let functions = get("Functions");
                let fs = functions.as_ref().and_then(Obj::items);
                let n = fs.map_or(0, Shared::len);
                let bounds = nums(get("Bounds"));
                let encode = nums(get("Encode"));
                let (lo, hi) = (domain.first().copied().unwrap_or(0.0), domain.get(1).copied().unwrap_or(1.0));
                let k = bounds.iter().take_while(|b| t >= **b).count().min(n.saturating_sub(1));
                let a = if k == 0 { lo } else { bounds.get(k - 1).copied().unwrap_or(lo) };
                let b = bounds.get(k).copied().unwrap_or(hi);
                let (e0, e1) = (encode.get(2 * k).copied().unwrap_or(0.0), encode.get(2 * k + 1).copied().unwrap_or(1.0));
                let u = if b != a { e0 + (t - a) / (b - a) * (e1 - e0) } else { e0 };
                let g = fs.and_then(|fs| fs.get(k)).ok_or(PsError::Ps("rangecheck", "Functions".into()))?;
                self.eval_inner(&g, &[u], depth + 1, visits)
            }
            _ => {
                self.out.warn(UNKNOWN_FUNCTIONS);
                let r = nums(get("Range"));
                Ok(r.chunks(2).map(|p| p.iter().sum::<f64>() / 2.0).collect())
            }
        }
    }
}

/// Whether `c` is `a` and `b` mixed linearly at `t` (0..1), each component to within half of an
/// 8-bit step.
fn is_mix(c: &Color, a: &Color, b: &Color, t: f32) -> bool {
    let parts = |c: &Color| match *c {
        Color::Rgb { r, g, b } => [r, g, b, 0.0],
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        Color::Gray { k } => [0.0, 0.0, 0.0, k],
        Color::Lab { l, a, b } => [l, a, b, 0.0],
    };
    let (c, a, b) = (parts(c), parts(a), parts(b));
    c.iter().zip(a.iter().zip(&b)).all(|(c, (a, b))| (a + (b - a) * t - c).abs() <= 0.5 / 255.0)
}

/// Is shading `sh` axial or radial (a gradient)?
fn is_gradient(sh: &DictRef) -> bool {
    matches!(sh.borrow().get(&Key::name("ShadingType")).and_then(Obj::as_num), Some(2.0 | 3.0))
}

/// How far past its ends a gradient runs on in its background, as a share of its length.
const PAST: f64 = 0.25;
/// How far apart the centers of two circles, one inside the other, may be, as a part of the
/// difference of their radii, for a radial gradient to have its focal point where their cone ends.
const HELD: f64 = 0.99;

/// How far (points) the sides of the polygon a radial shading's circle is cut to may lie inside it.
const RING_TOLERANCE: f64 = 0.01;
/// Most sides of that polygon.
const MAX_RING: usize = 1024;

/// The arrays of a shading that [`shading_extent`] reads whole.
pub(super) const EXTENT_ARRAYS: [&str; 2] = ["Extend", "Coords"];

/// The part of `area` (in the document) that axial or radial shading `sh`, mapped into the
/// document by `m`, paints, as a convex polygon; `None` when it paints all of it. Without
/// `Extend` an axial shading paints only between the lines through its ends across its axis, and
/// a radial one only over its circles (PLRM 3rd ed. §4.9.3, shading types 2 and 3: `Extend`
/// defaults to `[false false]`). A radial shading extended at one end only, or between two circles
/// that both have a radius, is not bounded here ([`shading_area`] bounds it).
pub(super) fn shading_extent(sh: &DictRef, m: Affine, area: Rect) -> Option<Vec<Point>> {
    let d = sh.borrow();
    let nums = |k: &str| -> Vec<f64> {
        d.get(&Key::name(k)).and_then(Obj::items).map(|i| i.borrow().iter().filter_map(Obj::as_num).collect()).unwrap_or_default()
    };
    let extend: Vec<bool> = d
        .get(&Key::name("Extend"))
        .and_then(Obj::items)
        .map(|i| i.borrow().iter().map(|o| matches!(o, Obj::Bool(true))).collect())
        .unwrap_or_default();
    let (e0, e1) = (extend.first().copied().unwrap_or(false), extend.get(1).copied().unwrap_or(false));
    if (e0 && e1) || area.width() <= 0.0 || area.height() <= 0.0 || m.determinant().abs() < 1e-12 || !m.as_coeffs().iter().all(|v| v.is_finite()) {
        return None;
    }
    let inv = m.inverse();
    // `area` in the shading's own space, where its axis and circles are.
    let corners: Vec<Point> =
        [(area.x0, area.y0), (area.x1, area.y0), (area.x1, area.y1), (area.x0, area.y1)].map(|(x, y)| inv * Point::new(x, y)).to_vec();
    let mut poly = corners.clone();
    let c = nums("Coords");
    let at = |i: usize| c.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0);
    match d.get(&Key::name("ShadingType")).and_then(Obj::as_num) {
        Some(2.0) => {
            let (p0, p1) = (Point::new(at(0), at(1)), Point::new(at(2), at(3)));
            let axis = p1 - p0;
            if axis.hypot2() < 1e-18 {
                return None;
            }
            if !e0 {
                poly = clip_half(&poly, |p| (p - p0).dot(axis));
            }
            if !e1 {
                poly = clip_half(&poly, |p| (p1 - p).dot(axis));
            }
        }
        Some(3.0) if !e0 && !e1 && ((at(2) <= 0.0 && at(5) > 0.0) || (at(5) <= 0.0 && at(2) > 0.0)) => {
            // The circles between a point and a circle cover the hull of that point and circle,
            // whether the shading grows from the point (`r0 <= 0 < r1`) or shrinks into it
            // (`r0 > 0 >= r1`).
            let (pt, outer_c, outer_r) = if at(2) > at(5) {
                (Point::new(at(3), at(4)), Point::new(at(0), at(1)), at(2))
            } else {
                (Point::new(at(0), at(1)), Point::new(at(3), at(4)), at(5))
            };
            // Enough sides that each lies within `RING_TOLERANCE` of the circle in the document
            // (the radius scaled by the most `m` stretches any direction), from 64 to `MAX_RING`.
            let [a, b, c, d, ..] = m.as_coeffs();
            let (sum, det) = (a * a + b * b + c * c + d * d, a * d - b * c);
            let stretch = ((sum + (sum * sum - 4.0 * det * det).max(0.0).sqrt()) / 2.0).sqrt();
            let r = outer_r * stretch;
            let sides = (std::f64::consts::PI / (1.0 - RING_TOLERANCE / r).clamp(-1.0, 1.0).acos()).ceil();
            let sides = if sides.is_finite() { (sides as usize).clamp(64, MAX_RING) } else { MAX_RING };
            let ring: Vec<Point> =
                (0..sides).map(|i| outer_c + Vec2::from_angle(i as f64 * std::f64::consts::TAU / sides as f64) * outer_r).collect();
            for edge in hull(&[ring, vec![pt]].concat()).windows(2) {
                if let [a, b] = edge {
                    let (a, b) = (*a, *b);
                    poly = clip_half(&poly, |p| (b - a).cross(p - a));
                }
            }
        }
        _ => return None,
    }
    // Nothing cut: it paints the whole area.
    if poly.len() == 4 && poly.iter().zip(&corners).all(|(a, b)| (*a - *b).hypot2() < 1e-18) {
        return None;
    }
    Some(poly.into_iter().map(|p| m * p).collect())
}

/// Convex polygon `poly` cut to where `f` (a linear function) is zero or more.
fn clip_half(poly: &[Point], f: impl Fn(Point) -> f64) -> Vec<Point> {
    let mut out = Vec::with_capacity(poly.len() + 1);
    for (i, &a) in poly.iter().enumerate() {
        let Some(&b) = poly.get((i + 1) % poly.len()) else { continue };
        let (fa, fb) = (f(a), f(b));
        if fa >= 0.0 {
            out.push(a);
        }
        if (fa >= 0.0) != (fb >= 0.0) {
            out.push(a.lerp(b, fa / (fa - fb)));
        }
    }
    out
}

/// The `ShadingType`, `Coords` and `Extend` of a shading.
pub(crate) type EndsKey = (Option<f64>, [Option<f64>; 6], [bool; 2]);

/// The entries [`shading_extent`] reads of shading `sh`, copied: a program can change them in the
/// dictionary while the gradient made of it is still the color, or is in a saved graphics state.
/// Of the `Coords`, the numbers: the gradient is made of those alone.
fn ends_of(sh: &DictRef) -> DictRef {
    let d = sh.borrow();
    let copied = |k: &str, n: usize, keep: fn(&&Obj) -> bool| {
        let items = d.get(&Key::name(k)).and_then(Obj::items)?;
        Some(Obj::array(items.borrow().iter().filter(keep).take(n).cloned().collect()))
    };
    let entries = [
        ("ShadingType", d.get(&Key::name("ShadingType")).cloned()),
        ("Coords", copied("Coords", 6, |o| o.as_num().is_some())),
        ("Extend", copied("Extend", 2, |_| true)),
    ];
    DictRef::new(entries.into_iter().filter_map(|(k, v)| Some((Key::name(k), v?))).collect())
}

/// What tells the ends of axial or radial shading `sh`.
pub(crate) fn ends_key(sh: &DictRef) -> EndsKey {
    let d = sh.borrow();
    let item = |k: &str, i: usize| d.get(&Key::name(k)).and_then(|o| o.items().and_then(|v| v.get(i)));
    (
        d.get(&Key::name("ShadingType")).and_then(Obj::as_num),
        std::array::from_fn(|i| item("Coords", i).and_then(|o| o.as_num())),
        std::array::from_fn(|i| matches!(item("Extend", i), Some(Obj::Bool(true)))),
    )
}

/// What the shading pattern last painted with paints, kept for the art painted with it next.
pub(crate) struct Ends {
    /// What tells its ends ([`ends_key`]), and pattern space → the document.
    pub key: EndsKey,
    pub m: Affine,
    /// Where `paints` was found: it holds for art inside.
    pub within: Rect,
    /// What the shading paints there ([`shading_area`]).
    pub paints: Option<Painted>,
    /// The clip to that, and the innermost clip and group (their ids) when it was made.
    pub clip: Option<(Arc<Clip>, [u32; 2])>,
}

/// How much of some art a gradient paints, or of an area a fill.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Whole,
    Some,
    Nothing,
}

/// How far (points) art may reach past the ends of a gradient that still paints it whole: a file
/// rounds its numbers.
const END_TOLERANCE: f64 = 0.01;
/// How far (points) an end may reach into art it only touches, and paint none of it: what working
/// out where it lies rounds off.
const TOUCH_TOLERANCE: f64 = 1e-6;

/// The part of the page a gradient that stops at an end paints.
pub(crate) struct Painted {
    pub path: kurbo::BezPath,
    pub rule: FillRule,
    /// Its outline as straight lines, where it goes through the area it was found for.
    edges: Vec<Line>,
}

impl Painted {
    /// What `path`, whose subpaths are closed, paints by `rule`, for art in `area`.
    fn new(path: kurbo::BezPath, rule: FillRule, area: Rect) -> Self {
        let edges = pieces(&path, area).flatten().collect();
        Self { path, rule, edges }
    }

    /// Its size for the operation budget: what telling how much of some art it covers takes, and
    /// its whole path, which a clip or a fill keeps.
    pub fn work(&self) -> u64 {
        (self.edges.len() + self.path.elements().len()) as u64
    }

    /// How much of `area`, in the area it was found for, it covers.
    pub fn part_of(&self, area: Rect) -> Part {
        let r = inner(area, END_TOLERANCE);
        if self.edges.iter().any(|l| crosses(*l, r)) {
            return Part::Some;
        }
        if fills(&self.path, self.rule, r.center()) {
            return Part::Whole;
        }
        // It can still paint a strip along a side, thinner than the tolerance.
        let r = inner(area, TOUCH_TOLERANCE);
        if self.edges.iter().any(|l| crosses(*l, r)) { Part::Some } else { Part::Nothing }
    }
}

/// How much of `area` the fill of `path` by `rule` paints, which closes its open subpaths: some of it when its outline
/// goes through `area`. `count` is called for each piece of the outline that is looked at, up to the first one that
/// goes through `area`, and an error of it ends the search. No piece is kept.
pub(super) fn fill_reaches(path: &kurbo::BezPath, rule: FillRule, area: Rect, mut count: impl FnMut() -> Res) -> Res<Part> {
    let path = close_open_subpaths(path);
    let r = inner(area, TOUCH_TOLERANCE);
    for line in pieces(&path, area) {
        count()?;
        if line.is_some_and(|line| crosses(line, r)) {
            return Ok(Part::Some);
        }
    }
    // Without an edge in it, the fill paints all of it or none.
    Ok(if fills(&path, rule, r.center()) { Part::Whole } else { Part::Nothing })
}

/// The pieces that the outline of `path` is cut to for art in `area`, one at a time: the straight line that stands for
/// a piece, or `None` for one that lies beside `area` and for one that bends too much, whose halves come next.
fn pieces(path: &kurbo::BezPath, area: Rect) -> impl Iterator<Item = Option<Line>> {
    // A few thousand lines at most for each curve, however large the area is.
    let tolerance = (area.width().max(area.height()) * 3e-7).max(END_TOLERANCE);
    let mut segments = path.segments();
    let mut halves: Vec<kurbo::CubicBez> = vec![];
    std::iter::from_fn(move || {
        let c = halves.pop().or_else(|| segments.next().map(|s| s.to_cubic()))?;
        if !Rect::from_points(c.p0, c.p1).union(Rect::from_points(c.p2, c.p3)).overlaps(area) {
            return Some(None);
        }
        let line = Line::new(c.p0, c.p3);
        let bends = [c.p1, c.p2].iter().any(|p| line.nearest(*p, 1e-9).distance_sq > tolerance * tolerance);
        if bends {
            let (a, b) = c.subdivide();
            halves.extend([a, b]);
        }
        Some((!bends).then_some(line))
    })
}

/// `area` without what lies within `tolerance` of its sides.
fn inner(area: Rect, tolerance: f64) -> Rect {
    // Up to an end is not past it, and a path of no width or height has an area to paint too.
    let by = |size: f64| if size > 0.0 { -tolerance.min(size / 4.0) } else { tolerance };
    area.inflate(by(area.width()), by(area.height()))
}

/// Is `p` in the fill of `path`, whose subpaths are closed, by `rule`?
fn fills(path: &kurbo::BezPath, rule: FillRule, p: Point) -> bool {
    let turns = path.winding(p);
    if rule == FillRule::EvenOdd { turns % 2 != 0 } else { turns != 0 }
}

/// Does `l` go through `r`?
fn crosses(l: Line, r: Rect) -> bool {
    let d = l.p1 - l.p0;
    // The stretch of the line, from 0 to 1, on the inner side of each side of `r`.
    let (mut from, mut to) = (0.0f64, 1.0f64);
    for (towards, room) in [(-d.x, l.p0.x - r.x0), (d.x, r.x1 - l.p0.x), (-d.y, l.p0.y - r.y0), (d.y, r.y1 - l.p0.y)] {
        if towards < 0.0 {
            from = from.max(room / towards);
        } else if towards > 0.0 {
            to = to.min(room / towards);
        } else if room < 0.0 {
            return false;
        }
    }
    from <= to
}

/// The part of `area` (in the document) that axial or radial shading `sh`, mapped into the document
/// by `m`, paints; `None` when it paints all of it. Circles reach past `area` where they do.
pub(super) fn shading_area(sh: &DictRef, m: Affine, area: Rect) -> Option<Painted> {
    let painted = match shading_extent(sh, m, area) {
        Some(pts) if pts.len() < 3 => Painted::new(kurbo::BezPath::new(), FillRule::NonZero, area),
        Some(pts) => Painted::new(polygon(&pts), FillRule::NonZero, area),
        None => Painted::new(circles_area(sh, m, area)?, FillRule::EvenOdd, area),
    };
    (painted.part_of(area) != Part::Whole).then_some(painted)
}

/// The largest coordinate of a circle that bounds what a shading paints: past it, a circle has too
/// many pieces.
const MAX_CIRCLE: f64 = 1e12;

/// [`shading_area`], as an even-odd path, for a radial shading that [`shading_extent`] doesn't
/// bound: it starts from a circle with a radius, or extends at an end.
fn circles_area(sh: &DictRef, m: Affine, area: Rect) -> Option<kurbo::BezPath> {
    let (kind, coords, extend) = ends_key(&ends_of(sh));
    let [x0, y0, r0, x1, y1, r1] = coords.map(|c| c.unwrap_or(0.0));
    let from_a_point = extend == [false; 2] && (r0 <= 0.0) != (r1 <= 0.0);
    if kind != Some(3.0) || from_a_point || !m.is_finite() || m.determinant().abs() < 1e-12 {
        return None;
    }
    let own = m.inverse().transform_rect_bbox(area);
    let numbers = [x0, y0, r0, x1, y1, r1, own.x0, own.y0, own.x1, own.y1];
    if !numbers.iter().all(|v| v.abs() <= MAX_CIRCLE) {
        return None;
    }
    let (start, end) = (Circle::new((x0, y0), r0.max(0.0)), Circle::new((x1, y1), r1.max(0.0)));
    Some(m * vectorcraft_pdf::radial_area(start, end, extend, own)?)
}

/// The convex hull of `pts`, counter-clockwise, its first point repeated at the end.
fn hull(pts: &[Point]) -> Vec<Point> {
    let mut p = pts.to_vec();
    p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let mut h: Vec<Point> = Vec::with_capacity(p.len() * 2);
    let turn = |h: &[Point], q: Point| match h {
        [.., a, b] => (*b - *a).cross(q - *a) <= 0.0,
        _ => false,
    };
    for &q in &p {
        while turn(&h, q) {
            h.pop();
        }
        h.push(q);
    }
    let lower = h.len() + 1;
    for &q in p.iter().rev().skip(1) {
        while h.len() >= lower && turn(&h, q) {
            h.pop();
        }
        h.push(q);
    }
    h
}

/// A closed path through `pts`.
pub(super) fn polygon(pts: &[Point]) -> kurbo::BezPath {
    let mut bp = kurbo::BezPath::new();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 {
            bp.move_to(*p);
        } else {
            bp.line_to(*p);
        }
    }
    bp.close_path();
    bp
}

/// Is shading `sh` one [`Interp::mesh_fill`] paints?
pub(super) fn is_mesh(sh: &DictRef) -> bool {
    matches!(sh.borrow().get(&Key::name("ShadingType")).and_then(Obj::as_num), Some(1.0 | 4.0 | 5.0 | 6.0 | 7.0))
}

/// Where a stitched function of linear interpolations changes slope (its bounds), when it is
/// one; `None` for functions that must be sampled. `depth` bounds the nesting the same way
/// [`Interp::eval`] does (`> 8`) and `visits` (shared by the whole recursion, incremented on
/// every call) bounds the total nodes looked at. Both are needed: the depth limit alone stops a
/// function that refers to itself in a cycle, but not one that fans out through shared children
/// (1025 references to a child a few levels deep is 1025^levels nodes without the visit cap). A
/// well-formed stitch of linear pieces is one level, at most `MAX_STITCH_STOPS + 1` pieces, so it
/// costs at most `MAX_STITCH_STOPS + 2` visits and is never cut off.
fn linear_points(f: &Obj, depth: u32, visits: &mut usize) -> Option<Vec<f64>> {
    *visits += 1;
    if depth > 8 || *visits > 2 * (MAX_STITCH_STOPS + 1) {
        return None;
    }
    let Obj::Dict(d) = f else { return None };
    let d = d.borrow();
    let num = |k: &str| d.get(&Key::name(k)).and_then(Obj::as_num);
    match num("FunctionType")? {
        2.0 if num("N").unwrap_or(1.0) == 1.0 => Some(vec![]),
        // A sampled function of one input, interpolated linearly: straight between its samples.
        0.0 if depth == 0 && num("Order").unwrap_or(1.0) == 1.0 => {
            let nums = |k: &str| -> Vec<f64> {
                d.get(&Key::name(k)).and_then(Obj::items).map(|i| i.borrow().iter().filter_map(Obj::as_num).collect()).unwrap_or_default()
            };
            let (domain, size, encode) = (nums("Domain"), nums("Size"), nums("Encode"));
            let ([a, b], [s]) = (<[f64; 2]>::try_from(domain).ok()?, <[f64; 1]>::try_from(size).ok()?);
            if !(1.0..=MAX_STITCH_STOPS as f64).contains(&s) || !a.is_finite() || !b.is_finite() {
                return None;
            }
            let (e0, e1) = (encode.first().copied().unwrap_or(0.0), encode.get(1).copied().unwrap_or(s - 1.0));
            if e1 == e0 || !e0.is_finite() || !e1.is_finite() {
                return None;
            }
            // Where each sample index `k` falls in the domain, through `Encode`.
            Some((0..s as usize).map(|k| a + (k as f64 - e0) * (b - a) / (e1 - e0)).filter(|x| x.is_finite()).collect())
        }
        3.0 => {
            let items = d.get(&Key::name("Functions"))?.items()?;
            // More pieces than the stop cap allows: sample the function instead (tested before
            // `to_vec`, so a huge `Functions` array is not copied only to be rejected). Each stop
            // runs [`Interp::eval`], which reads one piece, so a short `Bounds` with a huge
            // `Functions` would still be O(stops * Functions) to find each piece without this.
            if items.len() > MAX_STITCH_STOPS + 1 {
                return None;
            }
            let fs = items.to_vec();
            if !fs.iter().all(|g| linear_points(g, depth + 1, visits).is_some_and(|p| p.is_empty())) {
                return None;
            }
            // The caller samples a function of more bounds than the cap: they aren't read.
            let bounds = d.get(&Key::name("Bounds"))?.items().filter(|b| b.len() <= MAX_STITCH_STOPS)?;
            Some(bounds.borrow().iter().filter_map(Obj::as_num).collect())
        }
        _ => None,
    }
}

/// The clip path a clipping group of one shading rectangle (`shfill` through a clip) can be
/// filled with instead.
pub(crate) fn collapse(nodes: &mut [Arc<Node>], shadings: &HashSet<NodeId>) {
    for n in nodes.iter_mut() {
        let NodeKind::Group { children, clip: true } = &n.kind else {
            if let Some(c) = Arc::make_mut(n).children_mut() {
                collapse(c, shadings);
            }
            continue;
        };
        if let [clip, fill] = children.as_slice()
            && shadings.contains(&fill.id)
            && fill.extras().mask.is_none()
            && let (NodeKind::Path { path, rule, clipping: true, .. }, NodeKind::Path { .. }) = (&clip.kind, &fill.kind)
        {
            let mut p = Node::path(fill.id, path.clone(), (*fill.appearance).clone());
            if let NodeKind::Path { rule: r, .. } = &mut p.kind {
                *r = *rule;
            }
            *n = Arc::new(p);
            continue;
        }
        if let Some(c) = Arc::make_mut(n).children_mut() {
            collapse(c, shadings);
        }
    }
}
