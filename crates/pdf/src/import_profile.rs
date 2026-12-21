//! The CMYK profile a PDF's `ICCBased` CMYK spaces carry: when every such space in the file uses
//! the same profile, the imported document is tagged with it, so its CMYK colours show through it
//! and the open policies (Edit › Color Settings) apply to it. The profile's bytes are registered
//! as the document's own ([`cms::register_document_icc`]) and owned by the document
//! ([`vectorcraft_doc::Document::profile_owners`]), so a native save carries them.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, ObjectIdentifier, Stream};
use vectorcraft_color::cms::{self, ProfileKind};
use vectorcraft_doc::Document;

use crate::import_color::{direct, items, values};

/// The deepest nesting searched for colour spaces: the deepest direct nesting the parser reads.
/// A scan cut off deeper can't tell the profiles are one, and leaves the document untagged.
const MAX_DEPTH: u32 = 64;
/// The most `ICCBased` CMYK profile streams read.
const MAX_STREAMS: usize = 64;

/// Warning when the file's CMYK `ICCBased` spaces use profiles of their own that differ.
pub const MIXED_CMYK_PROFILES: &str = "CMYK colours in the file use different ICC profiles: they show through the working CMYK space";
/// Warning when the file's one CMYK profile can't be used.
fn unusable(e: &cms::CmsError) -> String {
    format!("{UNUSABLE} ({e}): they show through the working CMYK space")
}
/// How the warning that the file's one CMYK profile can't be used starts.
const UNUSABLE: &str = "the CMYK ICC profile the file's colours use can't be used";

/// Whether `w` is a warning on the CMYK profile of the file's `ICCBased` spaces (they differ, or
/// the one can't be used), which holds for a document read from the file another way too.
pub fn is_cmyk_profile_note(w: &str) -> bool {
    w == MIXED_CMYK_PROFILES || w.starts_with(UNUSABLE)
}

/// What the file's `ICCBased` CMYK spaces hold.
#[derive(Debug, PartialEq)]
enum CmykProfiles {
    /// None.
    None,
    /// One profile (the bytes of every such space are the same).
    One(Vec<u8>),
    /// Different profiles, or one that can't be read.
    Mixed,
}

/// The profiles of every `[/ICCBased stream]` space of four components in `pdf`.
fn cmyk_profiles(pdf: &Pdf) -> CmykProfiles {
    let mut walk = Walk { seen: HashSet::new(), found: CmykProfiles::None };
    for o in pdf.objects() {
        walk.visit(o, 0);
        if walk.found == CmykProfiles::Mixed {
            break;
        }
    }
    walk.found
}

struct Walk {
    seen: HashSet<ObjectIdentifier>,
    found: CmykProfiles,
}

impl Walk {
    fn visit(&mut self, o: Object<'_>, depth: u32) {
        if depth > MAX_DEPTH {
            self.found = CmykProfiles::Mixed;
        }
        if self.found == CmykProfiles::Mixed {
            return;
        }
        match o {
            Object::Array(a) => {
                self.icc_space(&a);
                for item in items(&a).filter_map(direct) {
                    self.visit(item, depth + 1);
                }
            }
            Object::Dict(d) => {
                for v in values(&d).filter_map(direct) {
                    self.visit(v, depth + 1);
                }
            }
            Object::Stream(s) => self.visit(Object::Dict(s.dict().clone()), depth + 1),
            _ => {}
        }
    }

    /// Note the profile of `a` when it is an `[/ICCBased stream]` space of four components.
    fn icc_space(&mut self, a: &Array<'_>) {
        let mut it = a.flex_iter();
        if it.next::<Name<'_>>().is_none_or(|n| n.as_ref() != b"ICCBased") {
            return;
        }
        let Some(stream) = it.next::<Stream<'_>>() else { return };
        if stream.dict().get::<u8>(b"N") != Some(4) {
            return;
        }
        if let Some(id) = stream.dict().obj_id()
            && !self.seen.insert(id)
        {
            return;
        }
        if self.seen.len() > MAX_STREAMS {
            self.found = CmykProfiles::Mixed;
            return;
        }
        self.found = match (crate::import_image::cmyk_profile(&stream), std::mem::replace(&mut self.found, CmykProfiles::None)) {
            (Some(bytes), CmykProfiles::None) => CmykProfiles::One(bytes),
            (Some(bytes), CmykProfiles::One(first)) if bytes == first => CmykProfiles::One(first),
            _ => CmykProfiles::Mixed,
        };
    }
}

/// When colours were painted in `ICCBased` CMYK spaces (`painted`), tag `doc` with the profile
/// those spaces in `pdf` hold, if they all hold the same one; a warning in `warnings` when they
/// don't or it can't be used.
pub(crate) fn adopt_cmyk(pdf: &Pdf, painted: bool, doc: &mut Document, warnings: &mut Vec<String>) {
    if !painted {
        return;
    }
    let warning = match cmyk_profiles(pdf) {
        CmykProfiles::One(bytes) => tag_cmyk(doc, &bytes).err(),
        CmykProfiles::Mixed => Some(MIXED_CMYK_PROFILES.to_string()),
        CmykProfiles::None => None,
    };
    if let Some(w) = warning.filter(|w| !warnings.contains(w)) {
        warnings.push(w);
    }
}

/// Tag `doc` with the CMYK profile `bytes` (registered as the document's own unless a profile
/// already available has those bytes) and keep it with the document → a warning when it can't
/// be used.
fn tag_cmyk(doc: &mut Document, bytes: &[u8]) -> Result<(), String> {
    let mut name = cms::IccProfile::from_bytes(None, bytes).map_err(|e| unusable(&e))?.name;
    // A profile already available under the description, with other bytes, is not the file's: the
    // file's is the document's own, named with its digest.
    if cms::profile(&name).is_some() && cms::icc_bytes(&name).ok().is_none_or(|known| *known != *bytes) {
        name = format!("{name} (document ICC {:x})", Sha256::digest(bytes));
    }
    let (info, owner) = cms::register_document_icc(bytes, &name).map_err(|e| unusable(&e))?;
    if info.kind != ProfileKind::Cmyk {
        return Err(unusable(&cms::CmsError::Unsupported(format!("{name} is not a CMYK profile"))));
    }
    doc.profile_owners.extend(owner);
    doc.color_profiles.cmyk = Some(info.name);
    Ok(())
}
