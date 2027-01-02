//! Image Tools › Color Mask (`addon.image.colorMask`, `addon.image.removeColorMask`,
//! `addon.image.applyColorMask`): colors of the selected images are hidden while their pixels
//! stay as they are. The colors are matched as Remove Background matches them ([`super::clear`]);
//! the image keeps its own pixels, and the mask's settings and the masked pixels are kept with it
//! ([`vectorcraft_doc::color_mask`]), so the mask can be changed, removed, or applied to the
//! pixels later. When an image's own pixels are replaced (a link updated or relinked), its mask is
//! applied to the new pixels ([`refresh`]). A recolor, Crop Image and Remove Background keep the
//! hidden pixels hidden without matching colors again: a recolor changes the mask's colors with the
//! image ([`recolored`]), and the other two cut and clear the masked pixels as they do the image's
//! own ([`MaskPixels`], [`keep_mask`]).
//!
//! A mask lists its colors as the numbers of the image's own pixels. A caller can give and read them
//! as the sRGB colors that the image shows instead ([`in_image_numbers`], [`shown_colors`]).

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_doc::color_mask::{ColorMask, MaskBackground, MaskMatch};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};

use super::super::super::fileio::pixel_icc;
use super::super::super::paint::{PROCESS_ON_TRANSPARENCY, colorized_with_process};
use super::super::super::{CommandSpec, Result, Session, bad, cmd};
use super::{DecodedImages, Settings, colors_in_srgb, decode, images, targets};

use vectorcraft_addons::image::mask::{APPLY_COLOR_MASK, COLOR_MASK, REMOVE_COLOR_MASK, masked, stale_in, stale_mask};
pub(crate) use vectorcraft_addons::image::mask::{MaskPixels, hides_its_colors, recolored};
use vectorcraft_addons::image::numbers::Numbers;

/// The params that set a mask; with none of them, Color Mask only reports.
const SETTINGS: [&str; 6] = ["background", "colors", "contiguous", "match", "tolerance", "softness"];

/// The warning of an edit, and of reading a document's linked files, after which an image shows
/// pixels that its color mask hid.
pub const MASK_NOT_MADE: &str =
    "A color mask can't be made for the new pixels of its image, so the pixels that it hid show. Run Color Mask on the image to see why";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.image.colorMask",
            "Color Mask…",
            ["Object", "Plug-ins", "Image Tools"],
            None,
            "{background?: \"edges\" (default: the most common color along the image's edges) | \"corners\" (the average of the image's four corner pixels that are not clear) | \"colors\" (the colors in `colors`), colors?: [color…] or one string of them (split by commas, spaces, tabs or line breaks; 1 to 16 hex colors or black, white, red, green and blue, as addon.image.removeBackground takes them; needed with background: colors), colorSpace?: \"image\" (default: `colors` are the numbers of each image's own pixels) | \"srgb\" (`colors` are sRGB colors as the image shows them, without the color that a grayscale image is colorized with, and each becomes the nearest 8-bit numbers of the image), contiguous?: bool (true: only matching pixels that reach in from an edge are hidden; false: wherever they are; true), match?: \"distance\" (default: a color's RGB distance from a hidden color) | \"channels\" (its largest difference on one of red, green and blue), tolerance?: 0..100 (% as addon.image.removeBackground measures it; a pixel this near a hidden color is hidden; 10), softness?: 0..100 (% past the tolerance over which pixels fade from hidden to shown; 10), ids?: [id…] (default: the selected images)} hide colors of each image without changing its pixels, as one undo step: the image keeps its own pixels, and the mask (these settings, and the image's pixels with the hidden colors made clear, made as Remove Background makes them) is kept with the image and saved with the document; the canvas, printing and separations, PDF, SVG, EPS, raster formats, DXF, EMF, WMF, the legacy .ai and the .ai editing data, copy and paste, and placing a document show the masked pixels, and a click on any part of the image's frame selects it (the Eyedropper, Object Mosaic, Create Gradient Mesh, Crop Image's trim and Image Trace read the image's own pixels); setting the mask again replaces it, and an image whose mask does not change is left as it is (no undo step when none changes); when the image's own pixels are replaced later (Update Link, Relink, a linked file read again on open), the mask is made again for the new pixels, with `colors` converted when these are in another RGB or gray profile, and a mask that can't be made for them hides nothing, with a warning in the reply when it hid pixels before; Crop Image and Remove Background keep hidden what the mask hides, and so does a recolor (Edit Colors, Recolor Artwork), which recolors each of `colors` when it changes the image's pixels and is refused for an image too large for its mask to follow, and an image with hidden pixels stays RGB when the new colors are CMYK; an object in `ids` that is not an image, a CMYK image, a linked image that shows its preview (embed or relink it first), an image too large to change, a mask that would hide every pixel, and a mask that would hide pixels of a grayscale image colorized with a process color (masked gray pixels have transparency, which only a spot color, black or white colorizes; each image is checked on the pixels its new mask shows) are refused. With none of background, colors, contiguous, match, tolerance and softness given, nothing changes and the mask settings of the first image (or the defaults when it has no mask) are returned, with `colors` in the numbers of its own pixels or, with colorSpace: \"srgb\", as sRGB colors → {changed: the images changed, ids, hidden: the pixels made fully clear in them} or {background, colors, contiguous, match, tolerance, softness, masked}",
            super::super::super::menucmds::has_image,
            color_mask
        ),
        cmd!(
            "addon.image.removeColorMask",
            "Remove Color Mask",
            ["Object", "Plug-ins", "Image Tools"],
            None,
            "{ids?: [id…] (default: the selected images)} take the color mask off each image, as one undo step: the image shows its own pixels again; images without a mask are left as they are (no undo step when none has one), and an object in `ids` that is not an image is refused → {changed, ids}",
            has_color_mask,
            remove_color_mask
        ),
        cmd!(
            "addon.image.applyColorMask",
            "Apply Color Mask",
            ["Object", "Plug-ins", "Image Tools"],
            None,
            "{ids?: [id…] (default: the selected images)} make each image's color mask part of its pixels, as one undo step: the masked pixels become the image's own, embedded as a PNG with an alpha channel (a linked image is embedded), and the mask is taken off; a mask that hides nothing is only taken off (the image keeps its pixels and its link); images without a mask are left as they are (no undo step when none has one), and an object in `ids` that is not an image, and a mask made again for new pixels that would give a grayscale image colorized with a process color an alpha channel, are refused → {changed, ids}",
            has_color_mask,
            apply_color_mask
        ),
    ]
}

/// Enabled when a selected image has a color mask.
fn has_color_mask(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    if st.selection.objects.iter().any(|id| st.doc.node(*id).and_then(Document::color_mask_of).is_some()) {
        Ok(())
    } else {
        Err("select an image with a color mask".into())
    }
}

fn color_mask(s: &mut Session, p: &Value) -> Result<Value> {
    if !SETTINGS.iter().any(|k| p.get(*k).is_some_and(|v| !v.is_null())) {
        return report(s, p);
    }
    let settings = Settings::read(p, COLOR_MASK)?;
    // A preview step keeps the pixels it decodes for the next step; other runs keep none.
    let mut kept = std::mem::take(&mut s.decoded_images);
    let previewing = s.previewing;
    let found = mask_changes(s, p, &settings, previewing.then_some(&mut kept));
    s.decoded_images = kept;
    let changes = found?;
    let ids: Vec<u64> = changes.iter().map(|c| c.0.0).collect();
    let hidden: u64 = changes.iter().map(|c| c.3).sum();
    if !changes.is_empty() {
        s.edit("Color Mask", |d, _| {
            for (id, mask, blob, _) in changes {
                if let Some(blob) = blob {
                    d.images.entry(mask.key.clone()).or_insert(blob);
                }
                if let Some(n) = d.node_mut(id) {
                    n.extras_mut().color_mask = Some(Box::new(mask));
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": ids.len(), "ids": ids, "hidden": hidden }))
}

/// The images `p` names whose mask changes, each with its new mask, the masked pixels to add (when
/// the document doesn't have them) and how many pixels they hide.
type MaskChange = (NodeId, ColorMask, Option<ImageBlob>, u64);

/// The key of what a mask shows of an image, its masked pixels when it hides any, and how many.
type Shown = (String, Option<ImageBlob>, u64);

fn mask_changes(s: &Session, p: &Value, settings: &Settings, mut kept: Option<&mut DecodedImages>) -> Result<Vec<MaskChange>> {
    let st = s.doc()?;
    let srgb = colors_in_srgb(p, COLOR_MASK)?;
    // Each image's pixels once for the same colors, however many objects show them.
    let mut made: HashMap<(&str, Vec<[u8; 3]>), Shown> = HashMap::new();
    let mut numbers: HashMap<&str, Numbers> = HashMap::new();
    let mut out = vec![];
    for (id, im, blob) in images(s, p, COLOR_MASK)? {
        let old = st.doc.node(id).and_then(Document::color_mask_of);
        // Edges and corners list no colors, and need no profile.
        let own = if settings.colors().is_empty() { None } else { Some(&*numbers.entry(im.key.as_str()).or_insert_with(|| numbers_of(blob))) };
        let (settings, picked) = match own {
            Some(own) if srgb => (in_image_numbers(&st.doc, im, own, old, settings), settings.colors().to_vec()),
            Some(own) => (settings.clone(), settings.colors().iter().map(|c| own.shown(*c)).collect()),
            None => (settings.clone(), vec![]),
        };
        let at = (im.key.as_str(), settings.colors().to_vec());
        let (key, pixels, hidden) = match made.get(&at) {
            Some(m) => m.clone(),
            None => {
                let m = match masked(blob, &settings, kept.as_deref_mut(), COLOR_MASK)? {
                    Some((key, blob, hidden)) => (key, Some(blob), hidden),
                    None => (im.key.clone(), None, 0),
                };
                made.insert(at, m.clone());
                m
            }
        };
        let mask = ColorMask { picked, ..settings.mask(key, im.key.clone()) };
        let same = |old: &ColorMask| shown_colors(own, old) == shown_colors(own, &mask) && is_same_mask(&st.doc, old, &mask, pixels.as_ref());
        if old.is_some_and(same) {
            continue;
        }
        // Masked pixels that hide something have an alpha channel, which a grayscale image
        // colorized with a process color can't take. The pixels the new mask shows are checked,
        // made from the image's own pixels, not the ones an earlier mask shows.
        let shown = pixels.as_ref().or_else(|| st.doc.images.get(&mask.key));
        if st.doc.node(id).is_some_and(|n| refused_colorize(&st.doc, n, shown)) {
            return Err(bad(COLOR_MASK, PROCESS_ON_TRANSPARENCY));
        }
        let pixels = pixels.filter(|_| !st.doc.images.contains_key(&mask.key));
        out.push((id, mask, pixels, hidden));
    }
    Ok(out)
}

/// The numbers that the pixels of `blob` are in, read from its file's header.
pub(super) fn numbers_of(blob: &ImageBlob) -> Numbers {
    numbers_in(pixel_icc(&blob.bytes).unwrap_or_default())
}

/// The numbers of pixels that carry the profile `icc`, with color samples or gray ones, as
/// [`pixel_icc`] gives the two.
fn numbers_in((icc, color): (Vec<u8>, bool)) -> Numbers {
    Numbers::of(icc, color)
}

/// What [`pixel_icc`] gives for the first image of `doc` under one of `keys` that can be read and is
/// not the preview of a linked file. A preview is in sRGB whatever the file's profile is.
fn known_icc(doc: &Document, keys: &[&str]) -> Option<(Vec<u8>, bool)> {
    keys.iter().filter_map(|key| doc.images.get(*key)).filter(|blob| !blob.is_proxy()).find_map(|blob| pixel_icc(&blob.bytes))
}

/// The numbers that the colors of `m`, the mask of image `im` in the numbers of its own pixels
/// ([`in_own_numbers`]), are in. The pixels of the mask tell them when the image's own are missing or
/// a preview. `None` when `doc` has no others.
fn mask_numbers(doc: &Document, im: &ImageObject, m: &ColorMask) -> Option<Numbers> {
    known_icc(doc, &[&im.key, &m.key, &m.from]).map(numbers_in)
}

/// The sRGB color that color `i` of mask `m` stands for ([`ColorMask::picked`]), when the
/// numbers `numbers` of the image still give that color's numbers, or are not known.
fn picked_as(numbers: Option<&Numbers>, m: &ColorMask, i: usize) -> Option<[u8; 3]> {
    let (picked, color) = (m.picked.get(i)?, m.colors.get(i)?);
    numbers.is_none_or(|numbers| numbers.showing(*picked) == *color).then_some(*picked)
}

/// The sRGB colors that the colors of mask `m` show as in an image of the numbers `numbers`, each
/// as it was given when it was given in sRGB. A color that the mask has no sRGB color for stays as
/// it is when the numbers are not known.
fn shown_colors(numbers: Option<&Numbers>, m: &ColorMask) -> Vec<[u8; 3]> {
    let shown = |c: &[u8; 3]| numbers.map_or(*c, |numbers| numbers.shown(*c));
    m.colors.iter().enumerate().map(|(i, c)| picked_as(numbers, m, i).unwrap_or_else(|| shown(c))).collect()
}

/// `settings`, whose colors are in sRGB, with the numbers that image `im`, whose pixels are in the
/// numbers `own`, has for them. Several numbers can show as one color, so a color that the image's
/// mask `old` shows keeps the numbers it has there.
fn in_image_numbers(doc: &Document, im: &ImageObject, own: &Numbers, old: Option<&ColorMask>, settings: &Settings) -> Settings {
    let old = old.filter(|old| hides_its_colors(old)).map(|old| in_own_numbers(doc, im, old));
    let mut kept: Vec<([u8; 3], [u8; 3])> =
        old.map_or_else(Vec::new, |old| shown_colors(Some(own), &old).into_iter().zip(old.colors.iter().copied()).collect());
    let numbers = |c: &[u8; 3]| match kept.iter().position(|(shown, _)| shown == c) {
        Some(at) => kept.remove(at).1,
        None => own.showing(*c),
    };
    settings.with_colors(settings.colors().iter().map(numbers).collect())
}

/// Whether mask `old` of an image has the settings of `new` and hides the same pixels, whatever
/// sRGB colors the two were given. `pixels` are the masked pixels of `new`, when it hides any.
fn is_same_mask(doc: &Document, old: &ColorMask, new: &ColorMask, pixels: Option<&ImageBlob>) -> bool {
    let new = ColorMask { picked: old.picked.clone(), ..new.clone() };
    *old == new || (ColorMask { key: old.key.clone(), ..new } == *old && hides_the_same(doc, &old.key, pixels))
}

/// Whether the masked pixels stored in `doc` as `key` hide the same as `new`, made of the same
/// image: Crop Image writes the ones it cuts as another PNG than a mask made for the cut pixels.
fn hides_the_same(doc: &Document, key: &str, new: Option<&ImageBlob>) -> bool {
    let read = |blob| decode(blob, None, COLOR_MASK).ok().map(|(px, ..)| px);
    let (Some(old), Some(new)) = (doc.images.get(key).and_then(read), new.and_then(read)) else { return false };
    let (w, h) = old.dimensions();
    new.dimensions() == (w, h) && (0..w as usize * h as usize).all(|i| old.rgba16(i)[3] == new.rgba16(i)[3])
}

/// Whether masked pixels `shown`, made for image node `n`, have transparency that `n`'s colorize
/// color can't take: gray pixels with an alpha channel and a process color
/// ([`colorized_with_process`]).
fn refused_colorize(doc: &Document, n: &Node, shown: Option<&ImageBlob>) -> bool {
    shown.and_then(ImageBlob::gray_source).is_some_and(|g| g.alpha) && colorized_with_process(doc, n)
}

/// Color Mask without settings: the first image's mask settings, or the defaults, with the colors in
/// the numbers of the image's own pixels, which a new mask compares them with, or as the sRGB colors
/// that the image shows. It reads them for images a change would refuse too (CMYK, a linked image at
/// its preview), so the dialog opens.
fn report(s: &Session, p: &Value) -> Result<Value> {
    let srgb = colors_in_srgb(p, COLOR_MASK)?;
    let st = s.doc()?;
    let first = targets(s, p, COLOR_MASK)?.first().and_then(|id| st.doc.node(*id)).and_then(|n| match &n.kind {
        NodeKind::Image(im) => Document::color_mask_of(n).map(|m| (&**im, in_own_numbers(&st.doc, im, m))),
        _ => None,
    });
    let m = first.as_ref().map(|(_, m)| &**m);
    let listed = match &first {
        Some((im, m)) if srgb && hides_its_colors(m) => shown_colors(mask_numbers(&st.doc, im, m).as_ref(), m),
        _ => m.map_or_else(Vec::new, |m| m.colors.clone()),
    };
    let hex = |c: &[u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let colors = if listed.is_empty() { "#ffffff".to_string() } else { listed.iter().map(hex).collect::<Vec<_>>().join(", ") };
    let name = |v: Value| v.as_str().map(str::to_string).unwrap_or_default();
    Ok(json!({
        "background": name(serde_json::to_value(m.map_or(MaskBackground::Edges, |m| m.background)).unwrap_or_default()),
        "colors": colors,
        "contiguous": m.is_none_or(|m| m.contiguous),
        "match": name(serde_json::to_value(m.map_or(MaskMatch::Distance, |m| m.measure)).unwrap_or_default()),
        "tolerance": m.map_or(10.0, |m| m.tolerance),
        "softness": m.map_or(10.0, |m| m.softness),
        "masked": m.is_some(),
    }))
}

/// The image objects `p` names ([`targets`]: `ids`, or the selected images) that have a color mask.
fn masked_images(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    Ok(targets(s, p, cmd)?.into_iter().filter(|id| st.doc.node(*id).and_then(Document::color_mask_of).is_some()).collect())
}

fn remove_color_mask(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = masked_images(s, p, REMOVE_COLOR_MASK)?;
    if !ids.is_empty() {
        s.edit("Remove Color Mask", |d, _| {
            for id in &ids {
                if let Some(n) = d.node_mut(*id) {
                    n.extras_mut().color_mask = None;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": ids.len(), "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() }))
}

fn apply_color_mask(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = masked_images(s, p, APPLY_COLOR_MASK)?;
    // Each image's masked pixels, made again first when its own pixels changed since. A mask that
    // hides nothing (its masked pixels are the image's own) is only taken off: the image keeps its
    // pixels and its link.
    let mut made = vec![];
    {
        let st = s.doc()?;
        for id in &ids {
            let Some(n) = st.doc.node(*id) else { continue };
            let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) else { continue };
            let mask = match fresh(&st.doc, n, APPLY_COLOR_MASK) {
                Some(Ok(fresh)) => fresh,
                Some(Err(e)) => return Err(e),
                None => (m.clone(), None),
            };
            if mask.0.key == im.key {
                made.push((*id, None));
                continue;
            }
            let shown = st.doc.images.get(&mask.0.key).or(mask.1.as_ref());
            if refused_colorize(&st.doc, n, shown) {
                return Err(bad(APPLY_COLOR_MASK, PROCESS_ON_TRANSPARENCY));
            }
            let size = mask_size(shown, im.width, im.height);
            made.push((*id, Some((mask, size))));
        }
    }
    if !made.is_empty() {
        s.edit("Apply Color Mask", |d, _| {
            for (id, applied) in made {
                let Some(n) = d.node_mut(id) else { continue };
                n.extras_mut().color_mask = None;
                let Some(((mask, blob), (w, h))) = applied else { continue };
                if let Some(blob) = blob {
                    d.images.entry(mask.key.clone()).or_insert(blob);
                }
                let Some(n) = d.node_mut(id) else { continue };
                if let NodeKind::Image(im) = &mut n.kind {
                    // Masked pixels of another size than the object's keep its place and size.
                    if (w, h) != (im.width, im.height) {
                        im.xf *= Affine::scale_non_uniform(f64::from(im.width) / f64::from(w), f64::from(im.height) / f64::from(h));
                        (im.width, im.height) = (w, h);
                    }
                    im.key = mask.key;
                    im.link = None;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": ids.len(), "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>() }))
}

/// The size in pixels of masked pixels `blob` (from its header), or the object's when it can't be
/// read.
fn mask_size(blob: Option<&ImageBlob>, width: u32, height: u32) -> (u32, u32) {
    blob.and_then(|b| b.pixel_size()).filter(|(w, h)| *w > 0 && *h > 0).unwrap_or((width, height))
}

/// The mask of image node `n` made again for the image's own pixels, with the masked pixels when
/// `doc` doesn't have them: `None` when the mask is up to date (or `n` has none), an error when the
/// pixels can't be masked (missing, CMYK, a linked preview, too large, every pixel hidden, or
/// settings a file gave out of range). A mask that was made for the same file under another key
/// stays as it is ([`for_same_file`]).
fn fresh(doc: &Document, n: &Node, cmd: &str) -> Option<Result<(ColorMask, Option<ImageBlob>)>> {
    let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) else { return None };
    if !stale_mask(doc, n) {
        return None;
    }
    if let Some(same) = for_same_file(doc, im, m) {
        return Some(Ok((same, None)));
    }
    let m = in_own_numbers(doc, im, m);
    let made = || -> Result<(ColorMask, Option<ImageBlob>)> {
        let settings = Settings::of(&m).ok_or_else(|| bad(cmd, "the color mask's settings are out of range"))?;
        let blob = doc.images.get(&im.key).ok_or_else(|| bad(cmd, "the image's pixels are missing"))?;
        if im.link.is_some() && blob.is_proxy() {
            return Err(bad(cmd, "the linked image shows its preview: embed or relink it first"));
        }
        let (key, blob) = match masked(blob, &settings, None, cmd)? {
            Some((key, blob, _)) => {
                let blob = (!doc.images.contains_key(&key)).then_some(blob);
                (key, blob)
            }
            None => (im.key.clone(), None),
        };
        Ok((ColorMask { picked: m.picked.clone(), ..settings.mask(key, im.key.clone()) }, blob))
    };
    Some(made())
}

/// Mask `m` of image `im` with the pixels that it hides, when it was made for the file that the image
/// has under another key now, as after Unembed in the format that the image is stored in. `None` when
/// the files differ, or the masked pixels are not in `doc`.
fn for_same_file(doc: &Document, im: &ImageObject, m: &ColorMask) -> Option<ColorMask> {
    let (old, own) = (doc.images.get(&m.from)?, doc.images.get(&im.key)?);
    let same = m.key != im.key && !own.is_proxy() && old.mime == own.mime && old.bytes == own.bytes;
    let key = if m.key == m.from { &im.key } else { &m.key };
    (same && doc.images.contains_key(key)).then(|| ColorMask { key: key.clone(), from: im.key.clone(), ..m.clone() })
}

/// Give the color mask of image node `n` the `colors` it hides, in the numbers of the image's new
/// pixels, before [`refresh`] makes the mask for them. The masked pixels made from the old ones are
/// dropped, so [`in_own_numbers`] leaves the colors as they are.
pub(crate) fn set_hidden_colors(n: &mut Node, colors: Vec<[u8; 3]>) {
    let NodeKind::Image(im) = &n.kind else { return };
    let key = im.key.clone();
    if let Some(m) = n.extras_mut().color_mask.as_deref_mut()
        && m.from != key
    {
        (m.colors, m.key) = (colors, key);
    }
}

/// In an edit that gives image `id` of `d` the pixels stored as `key`: its color mask keeps its
/// settings, with the colors it lists in the numbers of the pixels it shows, and shows what `shown` says
/// of them. With `None`, a mask is left for [`refresh`] to make. Called before the image takes `key`.
pub(crate) fn keep_mask(d: &mut Document, id: NodeId, key: &str, shown: Option<MaskPixels>) {
    let (Some(shown), Some(old)) = (shown, d.node(id).and_then(Document::color_mask_of)) else { return };
    // The colors are read through the profile of the masked pixels ([`in_numbers_of`]), which can differ from that
    // of the image's own.
    let read_through = match &shown {
        MaskPixels::Own => d.images.get(key),
        MaskPixels::Masked(blob) => Some(blob),
    };
    let mut mask = read_through.map_or(Cow::Borrowed(old), |pixels| in_numbers_of(d, pixels, old)).into_owned();
    mask.from = key.to_owned();
    mask.key = match shown {
        MaskPixels::Own => key.to_owned(),
        MaskPixels::Masked(blob) => {
            let masked = blob.content_key();
            d.images.entry(masked.clone()).or_insert(blob);
            masked
        }
    };
    if let Some(n) = d.node_mut(id) {
        n.extras_mut().color_mask = Some(Box::new(mask));
    }
}

/// Mask `m` of image `im` with the colors it lists in the numbers of the image's own pixels
/// ([`in_numbers_of`]).
fn in_own_numbers<'a>(doc: &Document, im: &ImageObject, m: &'a ColorMask) -> Cow<'a, ColorMask> {
    doc.images.get(&im.key).map_or(Cow::Borrowed(m), |own| in_numbers_of(doc, own, m))
}

/// The colors mask `m` in `doc` lists, in the numbers of the pixels of `own` ([`in_numbers_of`]), or
/// `None` when they stay the same.
pub(crate) fn colors_in_numbers_of(doc: &Document, own: &ImageBlob, m: &ColorMask) -> Option<Vec<[u8; 3]>> {
    match in_numbers_of(doc, own, m) {
        Cow::Owned(m) => Some(m.colors),
        Cow::Borrowed(_) => None,
    }
}

/// Mask `m` of `doc` with the colors it lists in the numbers of the pixels of `own`. When those
/// pixels and the ones the mask was made from are drawn through different RGB or gray profiles
/// ([`Numbers`]), each color is converted between the two: the mask hides the color it was given, as
/// the image shows it. A color that the mask has in sRGB gets the numbers that show nearest to it.
/// Only such a color is converted when `doc` has no more than a linked file's preview of the old
/// pixels, which does not tell their profile. Reads only the images' headers.
fn in_numbers_of<'a>(doc: &Document, own: &ImageBlob, m: &'a ColorMask) -> Cow<'a, ColorMask> {
    let same = Cow::Borrowed(m);
    let shows_own = doc.images.get(&m.key).is_some_and(|shown| Arc::ptr_eq(&shown.bytes, &own.bytes));
    if shows_own || own.is_proxy() || !hides_its_colors(m) {
        return same;
    }
    let Some(new) = pixel_icc(&own.bytes) else { return same };
    // The masked pixels carry the profile of the pixels they were made from.
    let old = known_icc(doc, &[&m.key, &m.from]);
    if old.as_ref() == Some(&new) || (old.is_none() && m.picked.is_empty()) {
        return same;
    }
    let (old, new) = (old.map(numbers_in), numbers_in(new));
    if old.as_ref().is_some_and(|old| old.same_as(&new)) {
        return same;
    }
    let old = old.as_ref();
    let number = |(i, c): (usize, &[u8; 3])| match (picked_as(old, m, i), old) {
        // Several numbers can show as one color, so those that show it are kept.
        (Some(picked), None) if new.shown(*c) == picked => *c,
        (Some(picked), _) => new.showing(picked),
        (None, Some(old)) => new.converted(old, *c),
        (None, None) => *c,
    };
    let colors = m.colors.iter().enumerate().map(number).collect();
    Cow::Owned(ColorMask { colors, picked: shown_colors(old, m), ..m.clone() })
}

/// After an edit from `before` (`None`: everything is new, as after a document's links are read):
/// the color masks of images in `doc`'s art ([`Document::art_roots`]: layers, symbols, graph
/// designs, patterns, the original of the pattern being edited and the art of the stored brushes
/// while it is set on the document, opacity mask art included)
/// whose own pixels were replaced are made again for the new pixels ([`Refresh::made`]). Only the
/// art that changed since `before` is looked at. Returns whether an image now shows pixels that its
/// mask hid, because the mask can't be made for the new ones ([`MASK_NOT_MADE`]).
pub(crate) fn refresh(before: Option<&Document>, doc: &mut Document) -> bool {
    let old: Vec<&Arc<Node>> = before.map(|b| b.art_roots().collect()).unwrap_or_default();
    let mut pass = Refresh { before, doc: &*doc, made: HashMap::new(), blobs: vec![], lost: false };
    let mut fixed = vec![];
    for (i, root) in doc.art_roots().enumerate() {
        let counterpart = old.get(i).copied().filter(|o| o.id == root.id);
        if stale_in(doc, root, counterpart) {
            let mut root = root.clone();
            pass.fix(Arc::make_mut(&mut root));
            fixed.push((i, root));
        }
    }
    let (blobs, lost) = (pass.blobs, pass.lost);
    if fixed.is_empty() {
        return false;
    }
    for (key, blob) in blobs {
        doc.images.entry(key).or_insert(blob);
    }
    let mut fixed = fixed.into_iter().peekable();
    for (i, root) in doc.art_roots_mut().enumerate() {
        if fixed.peek().is_some_and(|(at, _)| *at == i)
            && let Some((_, new)) = fixed.next()
        {
            *root = new;
        }
    }
    lost
}

/// One [`refresh`] pass: the masks made so far, by the image's pixels, the old mask and whether a
/// process color colorizes the image (an image shown by many objects is decoded once),
/// each with whether it could be made for those pixels, the masked pixels to add to the document,
/// and whether an image shows pixels that its mask hid.
struct Refresh<'a> {
    before: Option<&'a Document>,
    doc: &'a Document,
    made: HashMap<(String, String, bool), (ColorMask, bool)>,
    blobs: Vec<(String, ImageBlob)>,
    lost: bool,
}

/// Whether the color mask of image node `n` of `doc` hides pixels.
fn hides_pixels(doc: &Document, n: &Node) -> bool {
    matches!((&n.kind, Document::color_mask_of(n)), (NodeKind::Image(im), Some(m))
        if m.made_for(im) && m.key != im.key && doc.images.contains_key(&m.key))
}

impl Refresh<'_> {
    /// Whether the mask of image node `n`, which is out of date, hid pixels: as the object was
    /// before the edit, or, for one that is new, when its masked pixels were made.
    fn hid_pixels(&self, n: &Node) -> bool {
        if let Some((before, (old, _))) = self.before.and_then(|before| Some((before, before.stored_node(n.id)?))) {
            return hides_pixels(before, old);
        }
        matches!((&n.kind, Document::color_mask_of(n)), (NodeKind::Image(im), Some(m))
            if m.key != m.from && m.key != im.key && self.doc.images.contains_key(&m.key))
    }

    /// Make the masks out of date in `n` (a copy of the document's art) again.
    fn fix(&mut self, n: &mut Node) {
        if let Some((mask, made)) = self.made(n) {
            self.lost = self.lost || (!made && self.hid_pixels(n));
            n.extras_mut().color_mask = Some(Box::new(mask));
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && stale_in(self.doc, &m.art, None)
        {
            self.fix(Arc::make_mut(&mut m.art));
        }
        for c in n.children_mut().into_iter().flatten() {
            if stale_in(self.doc, c, None) {
                self.fix(Arc::make_mut(c));
            }
        }
    }

    /// The mask of image node `n` made again for the image's own pixels ([`fresh`]), `None` when
    /// it is up to date, and whether it could be made for them. A mask that can't (every pixel
    /// hidden, CMYK pixels, a linked preview, too large, gray pixels with transparency under a
    /// process color) keeps its settings and hides nothing: the image shows its own pixels, and
    /// setting the mask again reports why.
    fn made(&mut self, n: &Node) -> Option<(ColorMask, bool)> {
        let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) else { return None };
        if !stale_mask(self.doc, n) {
            return None;
        }
        // The pixels of the old mask tell which numbers the colors are in.
        let at = (im.key.clone(), format!("{m:?}"), colorized_with_process(self.doc, n));
        if let Some(made) = self.made.get(&at) {
            return Some(made.clone());
        }
        let m = in_own_numbers(self.doc, im, m);
        let hides_nothing = || ColorMask { key: im.key.clone(), from: im.key.clone(), ..ColorMask::clone(&m) };
        let made = match fresh(self.doc, n, COLOR_MASK)? {
            Ok((mask, blob)) if refused_colorize(self.doc, n, blob.as_ref().or_else(|| self.doc.images.get(&mask.key))) => (hides_nothing(), false),
            Ok((mask, blob)) => {
                self.blobs.extend(blob.map(|b| (mask.key.clone(), b)));
                (mask, true)
            }
            Err(_) => (hides_nothing(), false),
        };
        self.made.insert(at, made.clone());
        Some(made)
    }
}
