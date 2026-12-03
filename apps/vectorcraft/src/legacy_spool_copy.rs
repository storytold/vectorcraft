//! Prepare an opaque copy for the Windows XPS-to-GDI conversion used by legacy queues.

use std::sync::Arc;

use craft_pdf::{
    cos::{DecodeBudget, Dict, Document, ObjRef, Object, content},
    interpret::InterpreterSettings,
    raster,
    spool_raster::{self, Flattened, Page, Sheet},
};

/// Keep the submission's original vector PDF when no transparent RGB sheet can be rendered.
pub(super) fn flatten(bytes: &[u8], grayscale: bool, grayscale_composed: bool) -> Option<Flattened> {
    craft_pdf::check_input_size(bytes.len()).ok()?;
    let bytes = Arc::new(bytes.to_vec());
    let doc = Document::open(bytes.clone()).ok()?;
    if !colour_spool_copy_allowed(&doc, grayscale && grayscale_composed) {
        return None;
    }

    let pdf = craft_pdf::open(bytes, None).ok()?;
    let pages = pdf.pages();
    let selected: Vec<_> = pages
        .iter()
        .map(|page| {
            let id = page.raw().obj_id()?;
            let object = ObjRef::new(id.obj_number.try_into().ok()?, id.gen_number.try_into().ok()?);
            if !page_draws_transparently(&doc, doc.get(object).as_dict()?) {
                return None;
            }
            let (width, height) = page.render_dimensions();
            let sheet = Sheet {
                size: [f64::from(width), f64::from(height)],
                display_to_user: kurbo::Affine::new(page.initial_transform(false).as_coeffs()).inverse().as_coeffs(),
                dpi: spool_raster::FLATTEN_DPI,
                grayscale,
            };
            Some(Page { object, sheet })
        })
        .collect();
    if selected.iter().all(Option::is_none) {
        return None;
    }

    let cache = raster::RenderCache::new();
    // The print composer has already applied printable layers, embedded permitted fonts and
    // outlined the others. Form/annotation appearances are intentionally outside this path.
    let settings = InterpreterSettings { render_annotations: false, view_auto_state: false, ..Default::default() };
    spool_raster::flatten_document(
        doc,
        &selected,
        || false,
        |index, tile| {
            let options = raster::Options {
                scale: [tile.scale; 2],
                size: Some([tile.width, tile.height]),
                offset: [tile.x as f32, tile.y as f32],
                ..Default::default()
            };
            let mut pixels = vec![0; (tile.width * tile.height * 4) as usize];
            let diagnostics = raster::render_into(&pages[index], &cache, &settings, &options, &mut pixels).ok()?;
            diagnostics.is_empty().then_some(pixels)
        },
    )
    .ok()
    .flatten()
}

/// Whether the content of `page` paints with transparency: a `gs` that sets a soft mask, a constant
/// alpha below 1 or a blend mode other than `Normal` or `Compatible`, an image with a soft mask, or
/// such paint inside a form XObject or tiling pattern it draws. Only what the content uses counts,
/// so a page that shares a transparent resource without painting with it keeps its vectors. Content
/// past the walk's budgets counts as transparent, which only costs a raster sheet.
fn page_draws_transparently(doc: &Document, page: &Dict) -> bool {
    let Some(contents) = page.get(b"Contents") else { return false };
    let resources = page.get(b"Resources").map(|r| doc.resolve(r));
    let mut walk = Walk { budget: DecodeBudget::page(), seen: Vec::new() };
    walk.content(doc, contents, resources.as_deref().and_then(Object::as_dict), 0)
}

/// The budgets of one page's transparency walk.
struct Walk {
    budget: DecodeBudget,
    /// The forms and patterns already walked: shared content is read once.
    seen: Vec<ObjRef>,
}

impl Walk {
    const MAX_DEPTH: usize = 16;
    const MAX_STREAMS: usize = 4096;

    fn content(&mut self, doc: &Document, contents: &Object, resources: Option<&Dict>, depth: usize) -> bool {
        if depth > Self::MAX_DEPTH {
            return true;
        }
        for read in self.budget.decode_contents_with_damage(doc, contents) {
            let Ok((bytes, _)) = read else { return true };
            for op in content::ops(&bytes) {
                let transparent = match op.op.as_slice() {
                    b"gs" => op.last_name().is_some_and(|name| self.named(doc, resources, b"ExtGState", name, depth, Self::state)),
                    b"Do" => op.last_name().is_some_and(|name| self.named(doc, resources, b"XObject", name, depth, Self::xobject)),
                    b"scn" | b"SCN" => op.last_name().is_some_and(|name| self.named(doc, resources, b"Pattern", name, depth, Self::xobject)),
                    b"BI" => op.inline.as_ref().is_some_and(|(dict, _)| soft_masked(dict)),
                    _ => false,
                };
                if transparent {
                    return true;
                }
            }
        }
        false
    }

    /// Looks `name` up in the `category` of `resources` and asks `check` about it.
    fn named(
        &mut self,
        doc: &Document,
        resources: Option<&Dict>,
        category: &[u8],
        name: &[u8],
        depth: usize,
        check: fn(&mut Self, &Document, Option<ObjRef>, &Dict, usize) -> bool,
    ) -> bool {
        let Some(group) = resources.and_then(|r| r.get(category)).map(|g| doc.resolve(g)) else { return false };
        let Some(entry) = group.as_dict().and_then(|g| g.get(name)) else { return false };
        let id = entry.as_ref();
        let object = doc.resolve(entry);
        object.as_dict().is_some_and(|dict| check(self, doc, id, dict, depth))
    }

    fn state(&mut self, doc: &Document, _: Option<ObjRef>, state: &Dict, _: usize) -> bool {
        let alpha = |key: &[u8]| state.get(key).map(|v| doc.resolve(v)).and_then(|v| v.as_f64()).is_some_and(|a| a < 1.0);
        let mask = state.get(b"SMask").map(|v| doc.resolve(v)).is_some_and(|m| m.as_name() != Some(b"None"));
        let blend = state.get(b"BM").map(|v| doc.resolve(v)).is_some_and(|bm| {
            let normal = |o: &Object| matches!(o.as_name(), Some(b"Normal" | b"Compatible"));
            match bm.as_ref() {
                Object::Array(modes) => !modes.first().is_none_or(normal),
                other => !normal(other),
            }
        });
        alpha(b"CA") || alpha(b"ca") || mask || blend
    }

    /// An image, form XObject or pattern: a soft-masked image, or transparent paint inside the
    /// form's or tiling pattern's content (with its own resources) or a shading pattern's state.
    fn xobject(&mut self, doc: &Document, id: Option<ObjRef>, dict: &Dict, depth: usize) -> bool {
        if dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image") {
            return soft_masked(dict);
        }
        if let Some(state) = dict.get(b"ExtGState").map(|s| doc.resolve(s))
            && state.as_dict().is_some_and(|s| self.state(doc, None, s, depth))
        {
            return true;
        }
        if !paints_content(dict) {
            return false;
        }
        let Some(id) = id else { return true };
        if self.seen.contains(&id) {
            return false;
        }
        if self.seen.len() >= Self::MAX_STREAMS {
            return true;
        }
        self.seen.push(id);
        let resources = dict.get(b"Resources").map(|r| doc.resolve(r));
        self.content(doc, &Object::Ref(id), resources.as_deref().and_then(Object::as_dict), depth + 1)
    }
}

/// An image that carries its own soft mask, or alpha in its JPEG 2000 data.
fn soft_masked(dict: &Dict) -> bool {
    dict.get(b"SMask").is_some_and(|m| m.as_name() != Some(b"None")) || dict.get(b"SMaskInData").and_then(Object::as_int).is_some_and(|n| n > 0)
}

/// RGB tiles cannot preserve profiled output, process or spot plates, or driver-side overprint.
/// A plate made of DeviceGray paint stays on the vector route. The engine can identify its
/// grayscale composite explicitly. Inspect the PDF to protect colour choices on either route.
fn colour_spool_copy_allowed(doc: &Document, grayscale_composed: bool) -> bool {
    const MAX_OBJECTS: usize = 1 << 16;
    let mut budget = DecodeBudget::page();
    let mut saw_rgb = false;
    for (index, (id, object)) in doc.scan_objects_checked().enumerate() {
        let Ok(object) = object else { return false };
        if index >= MAX_OBJECTS || !safe_colour(&object, 0) {
            return false;
        }
        let content = match object.as_ref() {
            Object::Dict(dict) if dict.get(b"Type").and_then(Object::as_name) == Some(b"Page") => dict.get(b"Contents").cloned(),
            Object::Stream(stream) if paints_content(&stream.dict) => Some(Object::Ref(id)),
            Object::Stream(stream) if stream.dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Image") => {
                saw_rgb |= rgb_image(&stream.dict);
                None
            }
            _ => None,
        };
        let Some(content) = content else { continue };
        for read in budget.decode_contents_with_damage(doc, &content) {
            let Ok((bytes, false)) = read else { return false };
            for op in content::ops(&bytes) {
                if matches!(op.op.as_slice(), b"k" | b"K") || !op.operands.iter().all(|operand| safe_colour(operand, 0)) {
                    return false;
                }
                if let Some((dict, _)) = op.inline.as_ref() {
                    if !safe_colour_dict(dict, 0) {
                        return false;
                    }
                    saw_rgb |= rgb_image(dict);
                }
                saw_rgb |=
                    matches!(op.op.as_slice(), b"rg" | b"RG") || (matches!(op.op.as_slice(), b"cs" | b"CS") && op.last_name() == Some(b"DeviceRGB"));
            }
        }
    }
    saw_rgb || grayscale_composed
}

fn paints_content(dict: &Dict) -> bool {
    dict.get(b"Subtype").and_then(Object::as_name) == Some(b"Form") || dict.get(b"PatternType").and_then(Object::as_int) == Some(1)
}

fn rgb_image(dict: &Dict) -> bool {
    matches!(dict.get(b"ColorSpace").or_else(|| dict.get(b"CS")).and_then(Object::as_name), Some(b"DeviceRGB" | b"RGB"))
}

fn safe_colour(value: &Object, depth: usize) -> bool {
    if depth >= 32 {
        return false;
    }
    match value {
        Object::Name(name) => !matches!(
            name.as_slice(),
            b"DeviceCMYK" | b"CMYK" | b"DeviceN" | b"Separation" | b"ICCBased" | b"CalRGB" | b"CalGray" | b"Lab" | b"Type3"
        ),
        Object::Array(items) => items.iter().all(|item| safe_colour(item, depth + 1)),
        Object::Dict(dict) => safe_colour_dict(dict, depth),
        Object::Stream(stream) => safe_colour_dict(&stream.dict, depth),
        _ => true,
    }
}

fn safe_colour_dict(dict: &Dict, depth: usize) -> bool {
    dict.iter().all(|(key, value)| {
        let permitted = match key.as_slice() {
            b"OutputIntents" | b"DefaultCMYK" | b"DefaultGray" | b"DefaultRGB" | b"Annots" => false,
            b"OP" | b"op" => matches!(value, Object::Bool(false)),
            _ => true,
        };
        permitted && safe_colour(value, depth + 1)
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use craft_pdf::cos::{SaveOptions, Stream, write_full};

    fn pdf(first: &[u8], overprint: bool, alpha_image: bool) -> Vec<u8> {
        let mut doc = Document::new_empty();
        let root = doc.root().unwrap();
        let tree = doc.get(root).as_dict().unwrap().reference(b"Pages").unwrap();
        let mut gs = Dict::new();
        gs.set("ca", Object::Real(0.5));
        if overprint {
            gs.set("OP", Object::Bool(true));
        }
        let mut states = Dict::new();
        states.set("Alpha", Object::Dict(gs));
        let mut resources = Dict::new();
        resources.set("ExtGState", Object::Dict(states));
        if alpha_image {
            let image = |colour: &str| {
                let mut image = Dict::new();
                image.set("Type", Object::name("XObject"));
                image.set("Subtype", Object::name("Image"));
                image.set("Width", Object::Int(1));
                image.set("Height", Object::Int(1));
                image.set("BitsPerComponent", Object::Int(8));
                image.set("ColorSpace", Object::name(colour));
                image
            };
            let mask = doc.add(Object::Stream(Stream::flate(image("DeviceGray"), &[128])));
            let mut rgb = image("DeviceRGB");
            rgb.set("SMask", Object::Ref(mask));
            let rgb = doc.add(Object::Stream(Stream::flate(rgb, &[255, 0, 0])));
            let mut xobjects = Dict::new();
            xobjects.set("Image", Object::Ref(rgb));
            resources.set("XObject", Object::Dict(xobjects));
        }
        let pages = [first, b"0.5 g 10 10 50 50 re f"].map(|paint| {
            let content = doc.add(Object::Stream(Stream::flate(Dict::new(), paint)));
            let mut page = Dict::new();
            page.set("Type", Object::name("Page"));
            page.set("Parent", Object::Ref(tree));
            page.set("MediaBox", Object::Array([0, 0, 120, 144].map(Object::Int).to_vec()));
            page.set("Contents", Object::Ref(content));
            page.set("Resources", Object::Dict(resources.clone()));
            Object::Ref(doc.add(Object::Dict(page)))
        });
        doc.update_dict(tree, |dict| {
            dict.set("Kids", Object::Array(pages.to_vec()));
            dict.set("Count", Object::Int(2));
        })
        .unwrap();
        write_full(&doc, &SaveOptions::default()).unwrap()
    }

    #[test]
    fn transparent_rgb_sheet_is_opaque_and_the_vector_sheet_is_retained() {
        let source = pdf(b"/Alpha gs 1 0 0 rg 10 10 50 50 re f", false, false);
        let copy = flatten(&source, false, false).unwrap();
        assert_ne!(copy.pdf, source);
        assert!(!copy.every_sheet);
        let doc = Document::open(Arc::new(copy.pdf)).unwrap();
        let root = doc.get(doc.root().unwrap());
        let tree = doc.resolve(root.as_dict().unwrap().get(b"Pages").unwrap());
        let pages = tree.as_dict().unwrap().get(b"Kids").unwrap().as_array().unwrap();
        assert_eq!(pages.len(), 2);
        let image_resources: Vec<_> = pages
            .iter()
            .map(|page| {
                let page = doc.resolve(page);
                let resources = doc.resolve(page.as_dict().unwrap().get(b"Resources").unwrap());
                resources.as_dict().unwrap().contains(b"XObject")
            })
            .collect();
        assert_eq!(image_resources, [true, false]);
    }

    #[test]
    fn live_process_colour_overprint_and_plain_vectors_are_preserved() {
        assert!(flatten(&pdf(b"/Alpha gs 0 1 0 0 k 10 10 50 50 re f", false, false), false, false).is_none());
        assert!(flatten(&pdf(b"/Alpha gs 1 0 0 rg 10 10 50 50 re f", true, false), false, false).is_none());
        assert!(flatten(&pdf(b"1 0 0 rg 10 10 50 50 re f", false, false), false, false).is_none());
        let gray = pdf(b"/Alpha gs 0.6 g 10 10 50 50 re f", false, false);
        assert!(flatten(&gray, true, false).is_none());
        assert!(flatten(&gray, true, true).is_some());
    }

    #[test]
    fn a_soft_masked_rgb_image_does_not_need_vector_colour_operators() {
        let source = pdf(b"q 50 0 0 50 10 10 cm /Image Do Q", false, true);
        let copy = flatten(&source, false, false).unwrap();
        assert_ne!(copy.pdf, source);
        assert!(!copy.every_sheet);
    }
}
