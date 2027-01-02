//! Image Tools (`addon.image.*`), a built-in add-on. Remove Background makes the background of the
//! selected images transparent in their own pixels, as one undo step. The background is the most
//! common color along an image's edges, the average of its four corners, or colors the caller
//! picks. It is cleared where it reaches in from an edge, or wherever it is. The work is done here,
//! on the pixels; nothing is sent anywhere. Color Mask ([`mask`]) hides colors matched the same
//! way while the image keeps its pixels. Removing the background of an image that has a color mask
//! clears the masked pixels too, so the mask hides what it hid. They are VectorCraft additions. Its
//! submenu (Object › Plug-ins › Image Tools) and dialogs are the UI's.

mod mask;
#[cfg(test)]
mod tests;

pub use mask::MASK_NOT_MADE;
pub(crate) use mask::{
    MaskPixels, colors_in_numbers_of as mask_colors_in_numbers_of, hides_its_colors, keep_mask as keep_color_mask, recolored as recolored_color_mask,
    refresh as refresh_color_masks, set_hidden_colors,
};

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use super::super::paint::{PROCESS_ON_TRANSPARENCY, colorized_with_process};
use super::super::{CommandSpec, Result, Session, bad, checked_ids_param, cmd};
use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};

#[cfg(test)]
use vectorcraft_addons::image::DECODES;
use vectorcraft_addons::image::{Cleared, cmyk_refusal, colors_in_srgb, decode};
pub(crate) use vectorcraft_addons::image::{DecodedImages, Settings, clear};

/// Remove Background's command.
pub const REMOVE_BACKGROUND: &str = "addon.image.removeBackground";
const C: &str = REMOVE_BACKGROUND;

pub fn specs() -> Vec<CommandSpec> {
    let mut v = vec![cmd!(
        "addon.image.removeBackground",
        "Remove Background…",
        ["Object", "Plug-ins", "Image Tools"],
        None,
        "{background?: \"edges\" (default: the most common color along the image's edges; nothing is cleared when the edges hold at least as many clear pixels as pixels of that color) | \"corners\" (the average of the image's four corner pixels that are not clear; nothing is cleared when all four are clear) | \"colors\" (the colors in `colors`), colors?: [color…] or one string of them (split by commas, spaces, tabs or line breaks; 1 to 16 colors, each a hex color \"#rrggbb\" or \"#rgb\" with or without the # or one of black, white, red, green and blue; needed with background: colors, and checked but not used with edges or corners), colorSpace?: \"image\" (default: `colors` are the numbers of each image's own pixels) | \"srgb\" (`colors` are sRGB colors as the image shows them, without the color that a grayscale image is colorized with, and each becomes the nearest 8-bit numbers of the image), contiguous?: bool (true: only background pixels that reach in from an edge are cleared; false: they are cleared wherever they are; true), match?: \"distance\" (default: a color's RGB distance from a background color) | \"channels\" (its largest difference on one of red, green and blue), tolerance?: 0..100 (with distance, % of the largest RGB distance; with channels, % of 255 steps on one channel; a pixel this near a background color is cleared, and so is, with background: colors, a 16-bit pixel that rounds to one of `colors` at 8 bits; 10), softness?: 0..100 (% past the tolerance over which pixels fade from cleared to kept; 10), ids?: [id…] (default: the selected images)} make the background of each image transparent in its own pixels, as one undo step: the image stays an image, embedded as a PNG with an alpha channel at the depth of its pixels (16-bit images keep 16 bits and grayscale images stay gray) with the source's color profile and resolution, a linked image is embedded, and the color mask of an image keeps hiding the pixels that it hides (when its saved masked pixels can't be read or have another size, it is made again from its settings and can hide other pixels); a CMYK image, a linked image that shows its preview (embed or relink it first), an image too large to change, a result with no pixel left or none that the color mask shows, and a grayscale image colorized with a process color (which can't colorize gray pixels with transparency) are refused, and an image whose pixels do not change is left as it is (no undo step when none changes) → {changed: the images changed, ids, cleared: the pixels made fully clear in them}",
        can_remove_background,
        remove_background
    )];
    v.extend(mask::specs());
    v
}

fn can_remove_background(s: &Session) -> std::result::Result<(), String> {
    images(s, &json!({}), C).map(|_| ()).map_err(|error| error.to_string())
}

fn remove_background(s: &mut Session, p: &Value) -> Result<Value> {
    let settings = Settings::read(p, C)?;
    // A preview step keeps the pixels it decodes for the next step; other runs keep none.
    let mut kept = std::mem::take(&mut s.decoded_images);
    let previewing = s.previewing;
    let found = changes(s, p, &settings, previewing.then_some(&mut kept));
    s.decoded_images = kept;
    let changes = found?;
    let ids: Vec<u64> = changes.iter().map(|change| change.id.0).collect();
    let made_clear: u64 = changes.iter().map(|change| change.cleared).sum();
    if !changes.is_empty() {
        s.edit("Remove Background", |d, _| {
            for Change { id, blob, size, xf, shown, .. } in changes {
                let key = blob.content_key();
                d.images.entry(key.clone()).or_insert(blob);
                mask::keep_mask(d, id, &key, shown);
                if let Some(NodeKind::Image(im)) = d.node_mut(id).map(|n| &mut n.kind) {
                    im.key = key;
                    ((im.width, im.height), im.xf) = (size, xf);
                    im.link = None;
                }
            }
            Ok(())
        })?;
    }
    Ok(json!({ "changed": ids.len(), "ids": ids, "cleared": made_clear }))
}

/// An image whose pixels Remove Background changes: the new pixels and their size, how many of them
/// were made fully clear, the transform that keeps the image's place and size, and what its color
/// mask shows of the new pixels ([`MaskPixels`]).
struct Change {
    id: NodeId,
    blob: ImageBlob,
    size: (u32, u32),
    cleared: u64,
    xf: Affine,
    shown: Option<MaskPixels>,
}

/// The images `p` names (`ids`, or the selected images) whose pixels change, with their pixels
/// cleared as `settings` say. Decoded pixels are taken from and kept in `kept` when it is given.
fn changes(s: &Session, p: &Value, settings: &Settings, mut kept: Option<&mut DecodedImages>) -> Result<Vec<Change>> {
    let srgb = colors_in_srgb(p, C)? && !settings.colors().is_empty();
    let mut images: Vec<_> = images(s, p, C)?.into_iter().enumerate().collect();
    // The result has an alpha channel, which a grayscale image colorized with a process color
    // can't take. The pixels that are cleared are checked, the image's own, not the ones a color
    // mask shows.
    let st = s.doc()?;
    for (_, (id, _, blob)) in &images {
        if blob.gray_source().is_some() && st.doc.node(*id).is_some_and(|n| colorized_with_process(&st.doc, n)) {
            return Err(bad(C, PROCESS_ON_TRANSPARENCY));
        }
    }
    // The objects that show one image are worked on together: its pixels are cleared once, and what
    // was cleared in them is held for one image at a time.
    images.sort_by_key(|&(_, (_, im, _))| im.key.as_str());
    let mut changes = vec![];
    for objects in images.chunk_by(|(_, (_, a, _)), (_, (_, b, _))| a.key == b.key) {
        let Some(&(_, (_, _, blob))) = objects.first() else { continue };
        let own = if srgb { in_numbers_of(blob, settings) } else { settings.clone() };
        let Some(out) = clear(blob, &own, kept.as_deref_mut(), C)? else { continue };
        let mut masks: HashMap<String, Option<MaskPixels>> = HashMap::new();
        for &(at, (id, im, _)) in objects {
            // A file read at another size than the object's keeps the object's place and size.
            let xf = if (out.width, out.height) == (im.width, im.height) {
                im.xf
            } else {
                im.xf * Affine::scale_non_uniform(f64::from(im.width) / f64::from(out.width), f64::from(im.height) / f64::from(out.height))
            };
            let shown = match st.doc.node(id).and_then(|n| Some((n, Document::color_mask_of(n)?))) {
                Some((n, mask)) => match masks.entry(format!("{mask:?}")) {
                    Entry::Occupied(made) => made.get().clone(),
                    Entry::Vacant(made) => made.insert(mask_cleared(&st.doc, n, &out, kept.as_deref_mut())?).clone(),
                },
                None => None,
            };
            changes.push((at, Change { id, blob: out.blob.clone(), size: (out.width, out.height), cleared: out.cleared, xf, shown }));
        }
    }
    changes.sort_by_key(|(at, _)| *at);
    Ok(changes.into_iter().map(|(_, change)| change).collect())
}

/// `settings`, whose colors are in sRGB, with the colors in the numbers of the pixels of `blob`.
fn in_numbers_of(blob: &ImageBlob, settings: &Settings) -> Settings {
    let numbers = mask::numbers_of(blob);
    settings.with_colors(settings.colors().iter().map(|c| numbers.showing(*c)).collect())
}

/// What the color mask of image node `n` shows of the image once its background is cleared as `out`
/// says ([`MaskPixels::leveled`]). `None` when the engine makes the mask again for the new pixels.
fn mask_cleared(doc: &Document, n: &Node, out: &Cleared, kept: Option<&mut DecodedImages>) -> Result<Option<MaskPixels>> {
    MaskPixels::of(doc, n).map_or(Ok(None), |shown| shown.leveled(out, kept, C))
}

/// The image objects command `cmd` acts on (`ids`, each once, or the selected images), each with
/// its pixels, all checked before any is decoded: an object that is not an image, missing pixels,
/// a linked image that shows its preview and a CMYK image are errors, as is no image at all.
fn images<'a>(s: &'a Session, p: &Value, cmd: &str) -> Result<Vec<(NodeId, &'a ImageObject, &'a ImageBlob)>> {
    let st = s.doc()?;
    let mut images = vec![];
    for id in targets(s, p, cmd)? {
        let Some(NodeKind::Image(im)) = st.doc.node(id).map(|n| &n.kind) else { continue };
        let blob = st.doc.images.get(&im.key).ok_or_else(|| bad(cmd, "the image's pixels are missing"))?;
        // The preview stands in for a file that hasn't been read, or that is kept at its preview.
        if im.link.is_some() && blob.is_proxy() {
            return Err(bad(cmd, "the linked image shows its preview: embed or relink it first"));
        }
        if blob.is_cmyk() {
            return Err(cmyk_refusal(cmd));
        }
        images.push((id, &**im, blob));
    }
    Ok(images)
}

/// The image objects command `cmd` acts on: `ids`, each once, or the selected images. An object in
/// `ids` that is not an image is an error, as is no image at all.
fn targets(s: &Session, p: &Value, cmd: &str) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let ids: Vec<NodeId> = if p.get("ids").is_some_and(|v| !v.is_null()) {
        // Each image once, however often `ids` names it.
        let mut given = HashSet::new();
        let ids: Vec<NodeId> = checked_ids_param(s, p, "ids", cmd)?.into_iter().filter(|id| given.insert(*id)).collect();
        if let Some(id) = ids.iter().find(|id| !matches!(st.doc.node(**id).map(|n| &n.kind), Some(NodeKind::Image(_)))) {
            return Err(bad(cmd, format!("object {} is not an image", id.0)));
        }
        ids
    } else {
        st.selection.objects.iter().copied().filter(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Image(_)))).collect()
    };
    if ids.is_empty() {
        return Err(bad(cmd, "select an image"));
    }
    Ok(ids)
}
