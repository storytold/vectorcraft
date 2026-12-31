//! SVG 2 §12.4 (<https://www.w3.org/TR/SVG2/embedded.html#ForeignObjectElement>).
//! Read XHTML div, p, span and br as one area of type, without running HTML or resolving links.

use super::super::foreign_object::{is_clear, is_foreign, usvg_reads, warning};
use super::{
    Affine, Ctx, Justify, Paint, PendingText, Range, Rect, TextKind, TextRun, TextSlots, XNode, placeholder, qualifier, roxmltree, solid, with_runs,
};
use std::str::FromStr;
use vectorcraft_doc::AreaFit;

/// Pair each visible object with its original styles, as for SVG text. Leave an
/// unsupported object intact so the warning still counts it exactly once.
pub(super) fn replace(
    svg: &str,
    xml: &roxmltree::Document,
    styles: &roxmltree::Document,
    cx: &Ctx,
    shown: &[bool],
    slots: &mut TextSlots,
    edits: &mut Vec<(Range<usize>, String)>,
) -> Option<String> {
    let objects = xml.descendants().filter(|n| is_foreign(*n));
    let originals = styles.descendants().filter(|n| is_foreign(*n));
    let mut missing = shown.iter().filter(|v| **v).count();
    for ((n, original), visible) in objects.zip(originals).zip(shown) {
        if !*visible || n.ancestors().skip(1).any(|a| a.is_element() && !usvg_reads(a)) {
            continue;
        }
        let Some(q) = qualifier(svg, n) else { continue };
        let Some(text) = cx.label(original) else { continue };
        let mut out = String::new();
        placeholder(&mut out, q, &cx.css, n, original, &slots.prefix, slots.texts.len(), text.marker, &[], true);
        edits.push((n.range(), out));
        slots.texts.push(text);
        missing -= 1;
    }
    warning(missing)
}

impl Ctx {
    fn label(&self, n: XNode) -> Option<PendingText> {
        let length = |key, basis| self.length(self.css.own(n, key).as_deref().unwrap_or("0"), self.font_size(n), basis);
        let (vw, vh) = self.viewport;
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
        obj.para.justify = label.align?;
        // Diagram labels are often measured to the pixel in a font that isn't
        // installed here. Let area type fit a wider substitute in the same box.
        if obj.runs.iter().any(|r| r.style.no_break) {
            obj.area.fit = AreaFit::ShrinkText { min_percent: AreaFit::DEFAULT_MIN_PERCENT };
        }
        obj.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, w, h)) };
        obj.xf = Affine::translate((x, y));
        let marker = Rect::new(x, y, x + w, y + h);
        let servers = vec![(None, None); obj.runs.len()];
        let name = n.attribute("id").unwrap_or("").to_string();
        Some(PendingText { name, obj, servers, rest: vec![], paints: 0, non_scaling: false, under: None, marker })
    }
}

/// A block boundary separates adjacent text, but doesn't add a blank line
/// around a nested block. A br, even a repeated one, always adds a line.
#[derive(Default)]
struct Label {
    runs: Vec<TextRun>,
    align: Option<Justify>,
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
            let block = match n.tag_name().name() {
                "div" | "p" => true,
                "span" => false,
                "br" if !n.has_children() => {
                    if matches!(cx.prop(n, "visibility").as_deref(), Some("hidden" | "collapse")) {
                        return Some(());
                    }
                    self.pending = None;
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
        let mut part = String::new();
        for ch in text.chars() {
            if ch.is_ascii_whitespace() {
                if self.pending.is_none() && (!part.is_empty() || self.runs.last().is_some_and(|r| !r.text.ends_with('\n'))) {
                    self.pending = Some(' ');
                }
            } else {
                if let Some(space) = self.pending.take() {
                    part.push(space);
                }
                part.push(ch);
            }
        }
        if part.is_empty() {
            return Some(());
        }
        if is_foreign(parent) {
            return None;
        }
        self.align.get_or_insert_with(|| match cx.prop(parent, "text-align").as_deref() {
            Some("right" | "end") => Justify::Right,
            Some("center") => Justify::Center,
            _ => Justify::Left,
        });
        // HTML glyphs take color, never an inherited SVG fill or stroke.
        let mut style = cx.elem(parent).style.clone();
        let color = cx.prop(parent, "color").unwrap_or_else(|| "black".into());
        let color = svgtypes::Color::from_str(&color).ok()?;
        style.fill = if color.alpha == 0 { Paint::None } else { solid(color) };
        style.stroke = Paint::None;
        style.no_break = cx.prop(parent, "white-space").as_deref() == Some("nowrap");
        if let Some(last) = self.runs.last_mut().filter(|last| last.style == style) {
            last.text.push_str(&part);
        } else {
            self.runs.push(TextRun::new(part, style));
        }
        Some(())
    }
}
