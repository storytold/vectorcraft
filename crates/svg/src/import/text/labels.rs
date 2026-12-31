//! SVG 2 §12.4 (<https://www.w3.org/TR/SVG2/embedded.html#ForeignObjectElement>).
//! Read XHTML div, p, span and br as one area of type, without running HTML or resolving links.

use super::super::foreign_object::{is_clear, is_foreign, simplifies_box};
use super::{Affine, Ctx, FontDb, Justify, Paint, PendingText, Rect, TextKind, TextRun, XNode, solid, with_runs};
use std::str::FromStr;
use vectorcraft_doc::AreaFit;

impl Ctx {
    /// Nested SVG viewports and symbol view boxes set the percentage basis in local units.
    fn label_viewport(&self, n: XNode) -> (f64, f64) {
        let ancestors: Vec<_> =
            self.lineage(n).skip(1).filter(|a| a.has_tag_name((super::SVG_NS, "svg")) || a.has_tag_name((super::SVG_NS, "symbol"))).collect();
        let mut size = self.viewport;
        for svg in ancestors.into_iter().rev().skip(1) {
            let dimension = |key, basis| self.css.own(svg, key).and_then(|v| self.length(&v, self.font_size(svg), basis)).unwrap_or(basis);
            size = match svg.attribute("viewBox").and_then(|v| svgtypes::ViewBox::from_str(v).ok()) {
                Some(vb) if vb.w > 0.0 && vb.h > 0.0 => (vb.w, vb.h),
                _ if svg.has_tag_name("symbol") => size,
                _ => (dimension("width", size.0), dimension("height", size.1)),
            };
        }
        size
    }

    pub(super) fn label(&self, n: XNode) -> Option<(PendingText, bool)> {
        let length = |key, basis| self.length(self.css.own(n, key).as_deref().unwrap_or("0"), self.font_size(n), basis);
        let (vw, vh) = self.label_viewport(n);
        let (x, y) = (length("x", vw)?, length("y", vh)?);
        let (w, h) = (length("width", vw)?, length("height", vh)?);
        if w <= 0.0 || h <= 0.0 || [x, y, x + w, y + h].iter().any(|v| !(*v as f32).is_finite()) {
            return None;
        }
        let mut label = Label::default();
        for child in n.children() {
            label.collect(self, child)?;
        }
        let mut obj = with_runs(label.runs);
        obj.para.justify = label.align.first()?.1;
        if label.align.iter().any(|(_, align)| *align != obj.para.justify) {
            let mut styles = obj.paragraph_styles();
            for (start, align) in label.align {
                if let Some(style) = styles.get_mut(start) {
                    style.justify = align;
                }
            }
            obj.set_paragraph_styles(styles);
        }
        // Wrapping and unbreakable text can both overflow with a substitute font.
        obj.area.fit = AreaFit::ShrinkText { min_percent: AreaFit::DEFAULT_MIN_PERCENT };
        obj.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, w, h)) };
        if vectorcraft_text::layout(FontDb::global(), &obj).overflow {
            return None;
        }
        obj.xf = Affine::translate((x, y));
        let marker = Rect::new(x, y, x + w, y + h);
        let servers = vec![(None, None); obj.runs.len()];
        let name = n.attribute("id").unwrap_or("").to_string();
        Some((
            PendingText { name, obj, servers, rest: vec![], paints: 0, non_scaling: false, under: None, marker, force_visible: label.force_visible },
            label.simplified,
        ))
    }
}

/// A block boundary separates adjacent text, but doesn't add a blank line
/// around a nested block. A br, even a repeated one, always adds a line.
#[derive(Default)]
struct Label {
    runs: Vec<TextRun>,
    align: Vec<(usize, Justify)>,
    paragraph: usize,
    simplified: bool,
    force_visible: bool,
    pending: Option<char>,
}

impl Label {
    fn boundary(&mut self) {
        self.pending = self.runs.last().filter(|r| !r.text.ends_with('\n')).map(|_| '\n');
    }

    fn collect(&mut self, cx: &Ctx, n: XNode) -> Option<()> {
        if n.is_text() {
            let parent = n.parent_element()?;
            if !matches!(cx.prop(parent, "visibility").as_deref(), Some("hidden" | "collapse")) {
                self.append(cx, parent, n.text()?)?;
            }
        } else if n.is_element() {
            if n.has_attribute("hidden")
                || cx.css.own(n, "display").as_deref() == Some("none")
                || cx.css.own(n, "opacity").is_some_and(|s| is_clear(&s))
            {
                return Some(());
            }
            if n.tag_name().namespace() != Some("http://www.w3.org/1999/xhtml") {
                return None;
            }
            self.simplified |= simplifies_box(&cx.css.declared(n));
            let block = match n.tag_name().name() {
                "div" | "p" => true,
                "span" => false,
                "br" if !n.has_children() => {
                    if matches!(cx.prop(n, "visibility").as_deref(), Some("hidden" | "collapse")) {
                        return Some(());
                    }
                    if self.pending.take() == Some('\n')
                        && let Some(last) = self.runs.last_mut()
                    {
                        last.text.push('\n');
                        self.paragraph += 1;
                    }
                    self.paragraph += 1;
                    if let Some(last) = self.runs.last_mut() {
                        last.text.push('\n');
                    } else {
                        self.runs.push(TextRun::new("\n", cx.elem(n).style.clone()));
                    }
                    return Some(());
                }
                _ => return None,
            };
            if block {
                self.boundary();
            }
            for child in n.children() {
                self.collect(cx, child)?;
            }
            if block {
                self.boundary();
            }
        }
        Some(())
    }

    fn append(&mut self, cx: &Ctx, parent: XNode, text: &str) -> Option<()> {
        let space = cx.prop(parent, "white-space");
        let preserve = matches!(space.as_deref(), Some("pre" | "pre-wrap" | "break-spaces"));
        let lines = preserve || space.as_deref() == Some("pre-line");
        let align = match cx.prop(parent, "text-align").as_deref() {
            Some("right" | "end") => Justify::Right,
            Some("center") => Justify::Center,
            _ => Justify::Left,
        };
        let mut part = String::new();
        for ch in text.chars() {
            if !preserve && ch.is_ascii_whitespace() && !(lines && ch == '\n') {
                let after_text = if part.is_empty() { self.runs.last().is_some_and(|r| !r.text.ends_with('\n')) } else { !part.ends_with('\n') };
                if self.pending.is_none() && after_text {
                    self.pending = Some(' ');
                }
                continue;
            }
            match self.pending.take() {
                Some('\n') => {
                    part.push('\n');
                    self.paragraph += 1;
                }
                Some(' ') if ch != '\n' => part.push(' '),
                _ => {}
            }
            if self.align.last().is_none_or(|(p, _)| *p != self.paragraph) {
                self.align.push((self.paragraph, align));
            }
            part.push(ch);
            if ch == '\n' {
                self.paragraph += 1;
            }
        }
        if part.is_empty() {
            return Some(());
        }
        if is_foreign(parent) {
            return None;
        }
        // Only a wrapper that contributed text can override a hidden SVG ancestor.
        if !self.force_visible {
            self.force_visible =
                parent.ancestors().take_while(|a| !is_foreign(*a)).any(|a| cx.css.own(a, "visibility").as_deref() == Some("visible"));
        }
        // Native auto leading does not reproduce CSS line boxes. Check the effective
        // value on the text so a descendant can reset inherited spacing to normal.
        self.simplified |= cx.prop(parent, "line-height").is_some_and(|v| !matches!(v.as_str(), "normal" | "initial"));
        // HTML glyphs take color, never an inherited SVG fill or stroke.
        let mut style = cx.elem(parent).style.clone();
        let color = cx.prop(parent, "color").unwrap_or_else(|| "black".into());
        let color = svgtypes::Color::from_str(&color).ok()?;
        // Native solid character paint has no partial alpha.
        self.simplified |= matches!(color.alpha, 1..=254);
        style.fill = if color.alpha == 0 { Paint::None } else { solid(color) };
        style.stroke = Paint::None;
        style.no_break = matches!(space.as_deref(), Some("nowrap" | "pre"));
        if let Some(last) = self.runs.last_mut().filter(|last| last.style == style) {
            last.text.push_str(&part);
        } else {
            self.runs.push(TextRun::new(part, style));
        }
        Some(())
    }
}
