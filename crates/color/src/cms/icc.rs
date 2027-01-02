//! ICC profiles through `craft-cms` (pure Rust): built-in RGB spaces and user-supplied `.icc` files,
//! and the profiles exports embed ([`super::icc_bytes`]), written in code from the CMS.

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use craft_cms::pipeline::Stage;
use craft_cms::profile::Lut;
use craft_cms::{Builtin, ColorSpace, Curve, Intent as CmsIntent, Pcs, Profile, ProfileClass, Transform, TransformOptions, synth};

use super::{CmsError, Intent, ProfileKind, lab, profiles_generation, sha256_hex};

fn cms_intent(i: Intent) -> CmsIntent {
    match i {
        Intent::Perceptual => CmsIntent::Perceptual,
        Intent::RelativeColorimetric => CmsIntent::RelativeColorimetric,
        Intent::Saturation => CmsIntent::Saturation,
        Intent::AbsoluteColorimetric => CmsIntent::AbsoluteColorimetric,
    }
}

const INTENTS: [Intent; 4] = [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation, Intent::AbsoluteColorimetric];

fn intent_index(i: Intent) -> usize {
    INTENTS.iter().position(|x| *x == i).unwrap_or(1)
}

type Xf = Option<Arc<Transform>>;

/// The transform from `src` to `dst` without black-point compensation, which this module applies
/// itself. Matrix profiles convert through sampled curves, unless theirs are sampled finer. Tables
/// are evaluated exactly: a lookup table over the whole transform gives neighbouring shadows the
/// same result next to a linear-light connection space, and is off by several 8-bit steps where a
/// channel is near 0. Each profile converts with its table for `intent`, without one with its
/// perceptual table, and without either with its colorants and curves, in the order of ICC.1:2022,
/// 8.10.2. `None` when one of them has none of these.
fn transform(src: &Profile, dst: &Profile, intent: Intent) -> Xf {
    let options = TransformOptions { intent: cms_intent(intent), bpc: false, precise_float: false };
    // craft-cms samples curves at 4,096 steps.
    let coarse = |curve: &Curve| !matches!(curve, Curve::Table(samples) if samples.len() > 4097);
    let matrix = |p: &Profile| p.is_matrix_shaper() && p.b2a.iter().all(Option::is_none) && p.trc.iter().flatten().chain(&p.gray_trc).all(coarse);
    let xf = if matrix(src) && matrix(dst) { Transform::with_options(src, dst, options) } else { Transform::exact_with_options(src, dst, options) }
        .ok()?;
    // A malformed table can give another number of channels than its profile has.
    (xf.inputs() == src.channels() && xf.outputs() == dst.channels()).then(|| Arc::new(xf))
}

/// A direct transform's cache key: destination [`IccProfile::id`], [`profiles_generation`] it was
/// built in, intent index, black-point compensation. The id tells a reloaded profile from the old
/// one of the same name, which settings built before the reload still convert into; the
/// generation only lets the cache drop what reloads left behind.
type DirectKey = (u64, u64, usize, bool);

/// The transforms of [`IccProfile::to_same_model_of`]: into ProPhoto RGB's primaries with linear
/// tone curves, where black-point compensation is a linear remap, and from there into the
/// destination.
struct SameModel {
    into: Arc<Transform>,
    out_of: Arc<Transform>,
    /// Black-point luminances in the linear space. Both are zero when BPC is disabled.
    /// None means BPC was requested but a black point could not be measured.
    black: Option<[f32; 2]>,
}

/// A carried profile disappearing changes named lookups even when only numeric tables survive.
struct CatalogLifetime(bool);

impl Drop for CatalogLifetime {
    fn drop(&mut self) {
        if self.0 {
            super::installed_changed();
        }
    }
}

/// A parsed ICC profile plus lazily-built transforms to/from sRGB. A conversion out of a profile or
/// into one that has tables for that direction, but none for the intent asked for, uses the
/// perceptual table of that direction, or without one the profile's colorants and curves. It gives
/// `None` when the profile has none of these.
pub struct IccProfile {
    pub name: String,
    /// Unique to this instance: never reused, unlike its name or address.
    id: u64,
    pub kind: ProfileKind,
    /// The file it was loaded from (`None` for profiles made in code). Shared with `profile`.
    source: Option<Arc<Vec<u8>>>,
    identity: OnceLock<String>,
    /// The built-in CMYK space whose name is this CMYK profile's description.
    described_cmyk: Option<&'static str>,
    /// Whether it holds that space's paper and tables.
    generated_cmyk: OnceLock<bool>,
    /// The source black in linear ProPhoto, measured with each intent's transform.
    source_black: [OnceLock<Option<f32>>; 4],
    catalog_lifetime: CatalogLifetime,
    profile: Profile,
    to_srgb: [OnceLock<Xf>; 4],
    from_srgb: [OnceLock<Xf>; 4],
    /// sRGB → this profile through the linear connection with black-point compensation, by intent.
    /// Cached here rather than on the shared sRGB profile so transforms for a transient destination
    /// profile are released with it.
    from_srgb_bpc: [OnceLock<Option<Arc<SameModel>>>; 4],
    /// Direct transforms into other RGB profiles ([`Self::to_rgb_of`]), by destination, intent
    /// and black-point compensation.
    direct: Mutex<Vec<(DirectKey, Option<Arc<Direct>>)>>,
    /// Transforms into other profiles of the same model ([`Self::to_same_model_of`]), keyed as
    /// [`Self::direct`] is.
    same_model: Mutex<Vec<(DirectKey, Option<Arc<SameModel>>)>>,
}

/// A transform from one profile into an RGB profile without passing through sRGB: into the
/// destination's primaries with linear tone curves, where black-point compensation is a linear
/// remap, then onto its own curves.
struct Direct {
    to_linear: Arc<Transform>,
    /// Linear → the destination's curves; `None` when the destination isn't a matrix profile
    /// (the first transform goes straight into it, without compensation).
    to_dest: Option<Arc<Transform>>,
    /// The source black's luminance in the linear destination (0: no compensation).
    black: f32,
    /// Whether compensation was asked for but the source black can't be measured.
    bpc_skipped: bool,
}

impl std::fmt::Debug for IccProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IccProfile").field("name", &self.name).field("kind", &self.kind).finish()
    }
}

/// The profile's description, if it has one.
fn description(p: &Profile) -> Option<&str> {
    Some(p.description.trim_matches(char::from(0)).trim()).filter(|s| !s.is_empty())
}

/// `x` limited to 0..1. A value that is not a number, which a malformed curve or an input that
/// isn't one gives, is 0.
fn unit(x: f32) -> f32 {
    if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) }
}

/// `xf` of the color `v`, whose values are limited to 0..1 first.
fn eval(xf: &Transform, v: &[f32], out: &mut [f32]) -> Option<()> {
    let mut input = [0.0f32; 4];
    let input = input.get_mut(..v.len())?;
    input.iter_mut().zip(v).for_each(|(to, from)| *to = unit(*from));
    xf.eval_fast(input, out).ok()
}

/// The SHA-256 of the RGB and gray files that versions up to 0.27 wrote for the built-in spaces,
/// whose primaries they rounded otherwise.
const EARLIER_FILES: [(&str, &str); 12] = [
    (super::SRGB, "b4bbf9c90f5a08f889a91bda159d1c01b0745cc6f13fff741f059c2f810ae26d"),
    (super::DISPLAY_P3, "b7100c7bea0f970d4386d6741671465db37514ccc3e3747c6a698ca21b4e026e"),
    (super::PROPHOTO_RGB, "89a933fef549685db89f091f20f2d6ef1829bd1ce4a99ca5eeac3d71dd7d1077"),
    (super::WIDE_GAMUT_RGB, "b739a490d0682377c025555899c705f345fbf4db907928082af940ed0318d2ca"),
    (super::GRAY, "747a189cd1fe4d83294c77926219cc2eed3ac8a6b9f000d065652e128b5d6420"),
    // Those of versions up to 0.10 that didn't start every tag on a 4-byte boundary (#1584).
    (super::SRGB, "148b020e86e5e9fdf513456d19584cae7d3dd9a7e92a3b71eaee1866abe28bf9"),
    (super::PROPHOTO_RGB, "924d5e15866695437bf6adcfe02e65d98dbf1aa77bb69356447d90f4b79f2b73"),
    (super::WIDE_GAMUT_RGB, "c46923a68e1e79f471facd106ce49ec0666d8de6495196a7f9631fcb4e9b9d74"),
    // The RGB working spaces as versions up to 0.27 held them, some under other names.
    (super::SRGB, "2340f9a7ead5f4a59e9b9ec07a818ec96a0f5148b14a5afaae91a2ae4d827623"),
    (super::DISPLAY_P3, "8c264a232145ba78dcec227b0798b51038264126c7aeaae5b968b5b2a01a809b"),
    (super::PROPHOTO_RGB, "be34c720fce1b0932ce8930dd94ba9ba6eecd3252b9f6a56f62d7f6dfb8ec619"),
    (super::WIDE_GAMUT_RGB, "f04d47a1e8f203b5cc0156b8cab0a35137256730aad930f49330fe2ae76393a4"),
];

/// The present file of the built-in space that ICC `bytes`, written by an earlier version, are of.
/// Read as that, they convert as the space does now: an image tagged sRGB is in sRGB.
fn present_file(bytes: &[u8]) -> Option<Arc<[u8]>> {
    // They take under 700 bytes: a larger file is not digested.
    if bytes.len() >= 1024 {
        return None;
    }
    let digest = sha256_hex(bytes);
    let (name, _) = EARLIER_FILES.iter().find(|(_, earlier)| *earlier == digest)?;
    super::builtin_icc_bytes(name).ok()
}

/// An ICC file of this many bytes or more is refused.
pub const MAX_PROFILE: usize = 10 << 20;
/// Most values the lookup tables of a profile may hold together, one that several intents share
/// counted for each. Measured press profiles have about two million; each transform built from the
/// profile copies the tables it uses.
const MAX_TABLE_VALUES: usize = 16 << 20;

/// Whether each stage of `lut` takes as many channels as the one before gives. craft-cms runs one
/// that doesn't, and reads 0 for a channel it lacks: a press would lose its black.
fn stages_fit(lut: &Lut) -> bool {
    let end = lut.stages.iter().try_fold(lut.inputs, |channels, stage| {
        let takes = match stage {
            Stage::Curves(curves) | Stage::InvCurves(curves) if curves.iter().all(rises) => curves.len(),
            Stage::Curves(_) | Stage::InvCurves(_) => return None,
            Stage::Matrix { cols, .. } => *cols,
            // One point along a channel, where ICC asks for two, would leave the channel out.
            Stage::Clut(table) if table.grid().iter().all(|points| *points > 1) => table.inputs(),
            Stage::Clut(_) => return None,
            _ => channels,
        };
        (takes == channels).then(|| stage.outputs(channels))
    });
    end == Some(lut.outputs)
}

/// Whether the gamma of `curve` is positive, as craft-cms has it for curves made in code. Of
/// another, black is infinite.
fn rises(curve: &Curve) -> bool {
    match curve {
        Curve::Gamma(gamma) | Curve::Parametric { p: [gamma, ..], .. } => *gamma > 0.0,
        Curve::Identity | Curve::Table(_) => true,
    }
}

/// Refuse a file whose header says it is something this module can't convert with: craft-cms reads
/// an unknown connection space as XYZ, and keeps unknown classes and versions.
fn check_header(bytes: &[u8]) -> Result<(), CmsError> {
    let bad = |what: &str| Err(CmsError::BadProfile(format!("its {what} isn't supported")));
    if bytes.len() >= MAX_PROFILE {
        return Err(CmsError::BadProfile(format!("it takes {} MB or more", MAX_PROFILE >> 20)));
    }
    if !bytes.get(8).is_some_and(|major| (2..=4).contains(major)) {
        return bad("ICC version");
    }
    if !matches!(bytes.get(12..16), Some(b"scnr" | b"mntr" | b"prtr" | b"spac" | b"link" | b"abst" | b"nmcl")) {
        return bad("profile class");
    }
    // A device link names its destination there, and is refused later.
    if bytes.get(12..16) != Some(b"link") && !matches!(bytes.get(20..24), Some(b"XYZ " | b"Lab ")) {
        return bad("connection space");
    }
    Ok(())
}

/// Refuse a profile whose tag table lists a tag twice or whose localized names are too long.
fn check_tags(bytes: &[u8]) -> Result<(), CmsError> {
    if !localized_text_fits(bytes) {
        return Err(CmsError::BadProfile(format!("its localized names take more than {} KB", MAX_LOCALIZED_TEXT >> 10)));
    }
    if let Some(tag) = repeated_tag(bytes) {
        return Err(CmsError::BadProfile(format!("its tag table lists the `{}` tag more than once", String::from_utf8_lossy(&tag.to_be_bytes()))));
    }
    Ok(())
}

/// The profile in `bytes`, whose header [`check_header`] took, refused when it is damaged.
fn parse_contents(bytes: &[u8]) -> Result<Profile, CmsError> {
    check_tags(bytes)?;
    let p = Profile::parse(bytes).map_err(|e| CmsError::BadProfile(e.to_string()))?;
    if !p.a2b.iter().chain(&p.b2a).flatten().all(stages_fit) {
        return Err(CmsError::BadProfile("a lookup table's parts don't fit together".into()));
    }
    if p.trc.iter().flatten().chain(&p.gray_trc).any(|curve| !rises(curve)) {
        return Err(CmsError::BadProfile("a tone curve's gamma isn't positive".into()));
    }
    Ok(p)
}

/// The data of tag `sig` in ICC `bytes`, within the size the file declares, as the parser reads it.
fn tag_data<'a>(bytes: &'a [u8], sig: &[u8; 4]) -> Option<&'a [u8]> {
    let declared = be32(bytes, 0).filter(|size| *size >= 132);
    let bytes = declared.and_then(|size| bytes.get(..size)).unwrap_or(bytes);
    let (entries, _) = bytes.get(132..)?.as_chunks::<12>();
    let entry = entries.iter().take(be32(bytes, 128)?).find(|e| e.starts_with(sig))?;
    let offset = be32(entry, 4)?;
    bytes.get(offset..offset.checked_add(be32(entry, 8)?)?)
}

/// The ICC file `bytes` as long as its header says, which an image's profile must be: without the
/// bytes past that size, or with its real size in the header when that gives a larger one, or one
/// too small for a profile.
pub fn sized(bytes: &[u8]) -> Cow<'_, [u8]> {
    let declared = be32(bytes, 0).filter(|size| *size >= 132);
    if let Some(file) = declared.and_then(|size| bytes.get(..size)) {
        return Cow::Borrowed(file);
    }
    let mut file = bytes.to_vec();
    if let (Some(size), Ok(len)) = (file.get_mut(..4), u32::try_from(bytes.len())) {
        size.copy_from_slice(&len.to_be_bytes());
    }
    Cow::Owned(file)
}

fn digest(file: &[u8]) -> String {
    format!("icc:{}", sha256_hex(file))
}

fn be32(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at.checked_add(4)?).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as usize)
}

/// The Unicode name of an ICC v2 `desc` tag, which craft-cms doesn't read. A file may leave the
/// ASCII one empty.
fn unicode_description(bytes: &[u8]) -> Option<String> {
    let tag = tag_data(bytes, b"desc").filter(|t| t.starts_with(b"desc"))?;
    // After the ASCII name: a language code, the length in UTF-16 units, and the text.
    let at = be32(tag, 8)?.checked_add(12)?;
    let start = at.checked_add(8)?;
    let text = tag.get(start..start.checked_add(be32(tag, at.checked_add(4)?)?.checked_mul(2)?)?)?;
    let units: Vec<u16> = text.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    Some(String::from_utf16_lossy(&units))
}

/// The tone curve the `cicp` tag of an input or display RGB profile names, which takes the place of
/// the file's own curves. `None` for a transfer craft-cms has no curve for, which leaves the file's
/// own in place. PQ and HLG are among them: their light goes past white, and a file that names one
/// carries curves that bring it within range.
fn cicp_curves(bytes: &[u8], p: &Profile) -> Option<[Curve; 3]> {
    if p.color_space != ColorSpace::Rgb || !matches!(p.class, ProfileClass::Input | ProfileClass::Display) {
        return None;
    }
    let tag = tag_data(bytes, b"cicp").filter(|t| t.starts_with(b"cicp") && t.len() >= 12)?;
    craft_cms::builtin::cicp_rgb(1, u16::from(*tag.get(9)?), false)?.trc
}

#[cfg(test)]
std::thread_local! {
    /// How many times this thread compared a whole profile with a built-in press.
    pub(super) static PRESS_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether two CMYK profiles are of one press: the same paper, and inks that look the same through
/// the same tables. Curves that change nothing don't count. The tables that separate colors have to
/// be there for the same intents, but their inks may differ, as they do between versions of the app.
fn same_press(a: &Profile, b: &Profile) -> bool {
    let same = |a: &Option<Lut>, b: &Option<Lut>| match (a, b) {
        (Some(a), Some(b)) => {
            let working = |s: &&Stage| !matches!(s, Stage::Curves(curves) if curves.iter().all(Curve::is_identity));
            a.kind == b.kind && a.stages.iter().filter(working).eq(b.stages.iter().filter(working))
        }
        (None, None) => true,
        _ => false,
    };
    a.pcs == b.pcs
        && a.class == b.class
        && a.white_point == b.white_point
        && a.a2b.iter().zip(&b.a2b).all(|(a, b)| same(a, b))
        && a.b2a.iter().zip(&b.b2a).all(|(a, b)| a.is_some() == b.is_some())
}

impl IccProfile {
    /// The identity of this immutable parsed profile, independent of its registry name.
    pub(super) fn cache_id(&self) -> u64 {
        self.id
    }

    /// `profile` as made in code. One changed since it was made must have been encoded again
    /// ([`Profile::with_encoded_bytes`]): its file is what gets embedded.
    pub(super) fn from_profile(name: Option<String>, mut profile: Profile) -> Result<Self, CmsError> {
        let kind = match profile.color_space {
            ColorSpace::Rgb => ProfileKind::Rgb,
            ColorSpace::Cmyk => ProfileKind::Cmyk,
            ColorSpace::Gray => ProfileKind::Gray,
            other => return Err(CmsError::Unsupported(format!("profile colour space {other:?} is not RGB, CMYK or Gray"))),
        };
        // A display's white is the connection space's. ICC v4 has its media white say so, but some
        // files, such as those earlier versions wrote, name D65 there.
        if profile.class == ProfileClass::Display && profile.white_point.iter().all(|v| *v > 0.0) {
            profile.white_point = Builtin::Srgb.profile().white_point;
        }
        let described_cmyk =
            description(&profile).filter(|_| kind == ProfileKind::Cmyk).and_then(|own| super::BUILTIN_CMYK.into_iter().find(|name| *name == own));
        let name = name.or_else(|| description(&profile).map(str::to_string)).unwrap_or_else(|| format!("Untitled {kind:?} profile"));
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Ok(Self {
            name,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            kind,
            source: None,
            identity: OnceLock::new(),
            described_cmyk,
            generated_cmyk: OnceLock::new(),
            source_black: Default::default(),
            catalog_lifetime: CatalogLifetime(false),
            profile,
            to_srgb: Default::default(),
            from_srgb: Default::default(),
            from_srgb_bpc: Default::default(),
            direct: Mutex::new(Vec::new()),
            same_model: Mutex::new(Vec::new()),
        })
    }

    /// Refuse a profile that is damaged, or whose localized names are too long. A sound one that
    /// [`IccProfile::from_bytes`] refuses for its size, its lookup tables' size
    /// ([`CmsError::LargeTables`]) or its kind passes: another reader may read it. Past
    /// the size limit, or of another kind ([`check_header`]), only the tag table and the names are
    /// checked.
    pub fn check_contents(bytes: &[u8]) -> Result<(), CmsError> {
        if let Some(present) = present_file(bytes) {
            return Self::check_contents(&present);
        }
        if check_header(bytes).is_ok() { parse_contents(bytes).map(|_| ()) } else { check_tags(bytes) }
    }

    pub fn from_bytes(name: Option<String>, bytes: &[u8]) -> Result<Self, CmsError> {
        if let Some(present) = present_file(bytes) {
            let name = name.or_else(|| description(&Profile::parse(bytes).ok()?).map(str::to_string));
            return Ok(Self { source: Some(Arc::new(bytes.to_vec())), identity: digest(&present).into(), ..Self::from_bytes(name, &present)? });
        }
        check_header(bytes)?;
        let mut p = parse_contents(bytes)?;
        let stages = p.a2b.iter().chain(&p.b2a).flatten().flat_map(|lut| &lut.stages);
        let values: usize = stages.map(|s| if let Stage::Clut(table) = s { table.data().len() } else { 0 }).sum();
        if values > MAX_TABLE_VALUES {
            return Err(CmsError::LargeTables);
        }
        // The file, which the changes below leave as it is.
        let source = p.to_bytes();
        if description(&p).is_none()
            && let Some(name) = unicode_description(bytes)
        {
            p.description = name;
        }
        if let Some(curves) = cicp_curves(bytes, &p) {
            p.trc = Some(curves);
        }
        Ok(Self { source: Some(source), ..Self::from_profile(name, p)? })
    }

    pub(super) fn has_bytes(&self, bytes: &[u8]) -> bool {
        self.source.as_ref().is_some_and(|source| source.as_slice() == bytes)
    }

    pub(super) fn with_document_lifetime(mut self) -> Self {
        self.catalog_lifetime.0 = true;
        self
    }

    /// The profile as an ICC file: the bytes it was loaded from, else encoded.
    pub fn bytes(&self) -> Result<Vec<u8>, CmsError> {
        Ok(self.source.as_ref().map_or_else(|| encode(&self.profile), |file| file.to_vec()))
    }

    /// Whether this is the file written for the built-in RGB space `name`.
    pub(super) fn is_file_of_builtin(&self, name: &str) -> bool {
        super::BUILTIN_RGB.contains(&name) && super::builtin_icc_bytes(name).is_ok_and(|file| self.bytes().is_ok_and(|own| own[..] == file[..]))
    }

    /// A digest of its file at the size its header gives ([`sized`]).
    pub(super) fn identity(&self) -> &str {
        self.identity.get_or_init(|| self.source.as_ref().map_or_else(|| digest(&encode(&self.profile)), |file| digest(&sized(file))))
    }

    /// The built-in CMYK space whose generated profile this is: the one it is named after, when it
    /// holds that space's paper and its tables from inks to colors. Not its bytes: files of earlier
    /// versions pack the same tables differently and separate some colors into other inks. They are
    /// compared once for each profile.
    pub(super) fn builtin_cmyk(&self) -> Option<&'static str> {
        let name = self.described_cmyk?;
        let same = *self.generated_cmyk.get_or_init(|| {
            #[cfg(test)]
            PRESS_COMPARISONS.with(|count| count.set(count.get() + 1));
            let generated = super::builtin_icc_bytes(name).ok().and_then(|file| Profile::parse(&file).ok());
            generated.is_some_and(|generated| same_press(&self.profile, &generated))
        });
        same.then_some(name)
    }

    /// Whether this is the profile generated for the built-in CMYK space `name`. One with another
    /// description isn't compared.
    pub(super) fn is_builtin_cmyk(&self, name: &str) -> bool {
        self.described_cmyk == Some(name) && self.builtin_cmyk() == Some(name)
    }

    /// Whether this is a built-in press's file whose table for `intent`, perceptual or saturation,
    /// already maps zero to press black, as the generated one does: a dark gray separates the same.
    fn compensates_black(&self, intent: Intent) -> bool {
        let name = self.source.as_ref().and_then(|_| self.builtin_cmyk());
        let generated = name.and_then(|name| super::builtin_icc_bytes(name).ok()).and_then(|file| Self::from_bytes(None, &file).ok());
        let gray = |p: &Self| p.from_srgb([0.2; 3], intent);
        let grays = generated.and_then(|generated| gray(self).zip(gray(&generated)));
        grays.is_some_and(|(own, generated)| own.iter().zip(&generated).all(|(a, b)| (a - b).abs() < 0.005))
    }

    fn channels(&self) -> usize {
        match self.kind {
            ProfileKind::Cmyk => 4,
            ProfileKind::Gray => 1,
            ProfileKind::Rgb => 3,
        }
    }

    /// Whether the perceptual table of this profile stands in place of the one it lacks for `intent`:
    /// of the tables that take colors out of the profile with `out`, else of those that take them into it.
    fn perceptual_in_place(&self, intent: Intent, out: bool) -> bool {
        let tables = if out { &self.profile.a2b } else { &self.profile.b2a };
        tables[0].is_some() && !has_table(&self.profile, intent, out)
    }

    fn to_xf(&self, intent: Intent) -> Xf {
        self.to_srgb[intent_index(intent)].get_or_init(|| transform(&self.profile, Builtin::Srgb.profile(), intent)).clone()
    }

    fn inverse_xf(&self, intent: Intent) -> Xf {
        self.from_srgb[intent_index(intent)].get_or_init(|| transform(Builtin::Srgb.profile(), &self.profile, intent)).clone()
    }

    /// Device values (RGB / CMYK / Gray, 0..1) → sRGB.
    pub fn to_srgb(&self, v: &[f32], intent: Intent) -> Option<[f32; 3]> {
        let mut src = [0.0f32; 4];
        let channels = self.channels();
        src.get_mut(..channels)?.iter_mut().zip(v.iter()).for_each(|(dst, value)| *dst = *value);
        self.to_srgb_into(src.get(..channels)?, intent)
    }

    /// Convert an exact-width device pixel using the cached transform and stack storage.
    pub fn to_srgb_into(&self, v: &[f32], intent: Intent) -> Option<[f32; 3]> {
        if v.len() != self.channels() {
            return None;
        }
        let xf = self.to_xf(intent)?;
        let mut dst = [0.0f32; 3];
        eval(&xf, v, &mut dst)?;
        Some(dst.map(unit))
    }

    /// Device pixels `v` (RGB / CMYK / Gray, 0..1, the profile's channels a pixel, any number of
    /// pixels) → sRGB in `dst` (three values a pixel), converted with `intent` in one pass of the
    /// cached transform. `None` when `v` doesn't hold whole pixels, `dst` doesn't hold three values
    /// for each, or no transform can be built.
    pub fn to_srgb_pixels(&self, v: &[f32], dst: &mut [f32], intent: Intent) -> Option<()> {
        let n = self.channels();
        if !v.len().is_multiple_of(n) || dst.len() != v.len() / n * 3 {
            return None;
        }
        let xf = self.to_xf(intent)?;
        let within = |v: &f32| (0.0..=1.0).contains(v);
        let limited: Vec<f32>;
        let v = if v.iter().all(within) {
            v
        } else {
            limited = v.iter().map(|v| unit(*v)).collect();
            &limited
        };
        xf.convert_f32(v, n, dst, 3, false).ok()?;
        dst.iter_mut().for_each(|x| *x = unit(*x));
        Some(())
    }

    /// sRGB → device values.
    pub fn from_srgb(&self, rgb: [f32; 3], intent: Intent) -> Option<Vec<f32>> {
        let xf = self.inverse_xf(intent)?;
        let mut dst = vec![0.0f32; self.channels()];
        eval(&xf, &rgb, &mut dst)?;
        Some(dst.into_iter().map(unit).collect())
    }

    /// The device values of black, to measure the black of a profile that converts through its tables, or
    /// that has colorants and curves alone ([`Self::colorants_beside_tables`]). A CMYK profile's are the
    /// inks of its perceptual table: the black that the press is meant to print, where the
    /// colorimetric table may go on to darker inks. Other profiles, and one whose perceptual table
    /// has no black below L* 50, have those of the colorimetric table. They are the same for every
    /// intent, so that inks convert into the RGB they are shown with. `None` when the colorimetric
    /// table gives black no number.
    fn black_device(&self) -> Option<Vec<f32>> {
        let rel = Intent::RelativeColorimetric;
        let darkest = self.table_device(0.0, rel)?;
        // The black of a version 4 perceptual table is the reference medium's, but the tables
        // generated for the built-in presses start at zero, also in files of earlier versions.
        let reference = self.profile.version.0 >= 4 && self.described_cmyk.is_none();
        let black = if reference { lab::linear_to_srgb(REFERENCE_MEDIUM_BLACK) } else { 0.0 };
        let press = (self.kind == ProfileKind::Cmyk).then(|| self.table_device(black, Intent::Perceptual)).flatten();
        let dark = |inks: &Vec<f32>| self.to_srgb(inks, rel).is_some_and(|shown| lab::srgb_to_lab(shown).l <= 50.0);
        press.filter(dark).or(Some(darkest))
    }

    /// The device values that the sRGB `gray` converts to with `intent`. `None` when it doesn't, and
    /// when a malformed table gives values that aren't numbers, which aren't limited to 0 here.
    fn table_device(&self, gray: f32, intent: Intent) -> Option<Vec<f32>> {
        self.inverse_xf(intent)?;
        gray_device(&self.profile, gray, intent)
    }

    /// This RGB or gray profile without its tables, when colors go through its colorants and curves for
    /// `intent` although it has tables: colors that leave the profile with `out`, else those that enter
    /// it. `None` for a profile without tables and for one that converts through a table.
    fn colorants_beside_tables(&self, intent: Intent, out: bool) -> Option<Profile> {
        let p = &self.profile;
        let has_colorants = match self.kind {
            ProfileKind::Rgb => p.matrix.is_some() && p.trc.is_some(),
            ProfileKind::Gray => p.gray_trc.is_some(),
            ProfileKind::Cmyk => false,
        };
        let has_tables = p.a2b.iter().chain(&p.b2a).any(Option::is_some);
        let by_table = has_table(p, intent, out) || if out { p.a2b[0].is_some() } else { p.b2a[0].is_some() };
        if !has_colorants || !has_tables || by_table {
            return None;
        }
        let mut colorants = p.clone();
        (colorants.a2b, colorants.b2a) = Default::default();
        Some(colorants.with_encoded_bytes())
    }

    /// sRGB → device values with black-point compensation when `bpc` asks for it and the intent is
    /// not absolute. Uses the same ProPhoto connection and black-point remap as the other ICC paths,
    /// so an RGB colour separates into an output profile as LittleCMS/Illustrator does.
    pub fn from_srgb_with_bpc(&self, rgb: [f32; 3], intent: Intent, bpc: bool) -> Option<Vec<f32>> {
        if !bpc || intent == Intent::AbsoluteColorimetric {
            return self.from_srgb(rgb, intent);
        }
        let transform = self.from_srgb_bpc[intent_index(intent)]
            .get_or_init(|| {
                let source = super::builtin_rgb_cache(super::SRGB)?;
                source.build_model_transform(self, intent, true).map(Arc::new)
            })
            .clone()?;
        let mut linear = [0.0f32; 3];
        eval(&transform.into, &rgb, &mut linear)?;
        let [from, to] = transform.black.unwrap_or_default();
        let linear = remap_black(linear, from, to).map(unit);
        let mut out = vec![0.0f32; self.channels()];
        eval(&transform.out_of, &linear, &mut out)?;
        Some(out.into_iter().map(unit).collect())
    }

    /// Device values (RGB / CMYK / Gray, 0..1) → `dest`'s RGB, converted directly with `intent`:
    /// not through sRGB, so colours outside sRGB keep their place in a wider space. With `bpc`
    /// (and an intent other than absolute), this profile's black maps onto the destination's
    /// black (black-point compensation, the inks of [`Self::black_device`] and darker ones becoming
    /// RGB 0 rather than a dark grey). A `dest` that converts through tables gets no compensation, and
    /// neither do colors that leave this profile through its perceptual table in place of the one it
    /// lacks for `intent`. `None` when `dest` isn't RGB or no transform can be built.
    pub fn to_rgb_of(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<[f32; 3]> {
        self.to_rgb_of_with_status(dest, v, intent, bpc).map(|(rgb, _)| rgb)
    }

    /// [`Self::to_rgb_of`], and whether the conversion went without the black-point compensation
    /// asked for because this profile's black can't be measured, or because `dest` converts through
    /// tables and this is a CMYK profile.
    pub(super) fn to_rgb_of_with_status(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<([f32; 3], bool)> {
        let t = self.direct_xf(dest, intent, bpc && intent != Intent::AbsoluteColorimetric)?;
        let mut src = v.to_vec();
        src.resize(self.channels(), 0.0);
        let mut lin = [0.0f32; 3];
        eval(&t.to_linear, &src, &mut lin)?;
        let Some(to_dest) = &t.to_dest else { return Some((lin.map(unit), t.bpc_skipped)) };
        if t.black > 0.0 {
            lin = lin.map(|x| (x - t.black) / (1.0 - t.black));
        }
        let lin = lin.map(unit);
        let mut out = [0.0f32; 3];
        eval(to_dest, &lin, &mut out)?;
        Some((out.map(unit), t.bpc_skipped))
    }

    /// [`Self::to_rgb_of`] for a run of pixels: `v` holds this profile's channels a pixel, `out`
    /// three values a pixel. `None` when they don't hold the same number of whole pixels, `dest`
    /// isn't RGB or no transform can be built.
    pub fn to_rgb_pixels_of(&self, dest: &IccProfile, v: &[f32], out: &mut [f32], intent: Intent, bpc: bool) -> Option<()> {
        let n = self.channels();
        if !v.len().is_multiple_of(n) || out.len() != v.len() / n * 3 {
            return None;
        }
        let t = self.direct_xf(dest, intent, bpc && intent != Intent::AbsoluteColorimetric)?;
        let v: Vec<f32> = v.iter().map(|v| unit(*v)).collect();
        t.to_linear.convert_f32(&v, n, out, 3, false).ok()?;
        if let Some(to_dest) = &t.to_dest {
            let linear: Vec<f32> = out.iter().map(|x| unit(if t.black > 0.0 { (x - t.black) / (1.0 - t.black) } else { *x })).collect();
            to_dest.convert_f32(&linear, 3, out, 3, false).ok()?;
        }
        out.iter_mut().for_each(|x| *x = unit(*x));
        Some(())
    }

    /// Convert a device pixel to D50 Lab through the linear transform into ProPhoto RGB.
    pub(super) fn to_d50_lab(&self, v: &[f32], intent: Intent, bpc: bool) -> Option<(lab::Lab, bool)> {
        if v.len() != self.channels() {
            return None;
        }
        let prophoto = super::builtin_rgb_cache(super::PROPHOTO_RGB)?;
        // Normalize the source before the press separator maps zero to printable black.
        let xf = self.direct_xf(&prophoto, intent, false)?;
        let mut linear = [0.0f32; 3];
        eval(&xf.to_linear, v, &mut linear)?;
        if !linear.iter().all(|v| v.is_finite()) {
            return None;
        }
        let p = &prophoto.profile;
        let mut bpc_skipped = false;
        if bpc && intent != Intent::AbsoluteColorimetric {
            match self.source_black[intent_index(intent)].get_or_init(|| self.source_black_luminance(p, xf.to_linear.as_ref(), intent)) {
                // Inks darker than the black are black.
                Some(black) if *black > 0.0 => linear = remap_black(linear, *black, 0.0).map(|v| v.max(0.0)),
                Some(_) => {}
                None => bpc_skipped = true,
            }
        }
        let [r, g, b] = linear.map(f64::from);
        let xyz = p.matrix?.map(|[mr, mg, mb]| (r * mr + g * mg + b * mb) as f32);
        Some((lab::xyz_to_lab(xyz), bpc_skipped))
    }

    /// The C, M and Y (with no black) that this CMYK profile prints closest to `inks`,
    /// media-relative, searched for from `init`. `None` when the profile has no transform to Lab.
    pub(super) fn without_black(&self, inks: [f32; 4], init: [f32; 3]) -> Option<[f32; 3]> {
        let lab = |inks: [f32; 4]| self.to_d50_lab(&inks, Intent::RelativeColorimetric, false).map(|(lab, _)| lab);
        let target = lab(inks)?;
        // Inks the transform fails on are as far away as can be, so the search doesn't step there.
        let far = lab::Lab::new(1e6, 0.0, 0.0);
        Some(super::GenericCmyk::solve_cmy_in(|[c, m, y]| lab([c, m, y, 0.0]).unwrap_or(far), target, init))
    }

    fn direct_xf(&self, dest: &IccProfile, intent: Intent, bpc: bool) -> Option<Arc<Direct>> {
        if dest.kind != ProfileKind::Rgb {
            return None;
        }
        let generation = profiles_generation();
        let key = (dest.id, generation, intent_index(intent), bpc);
        let mut cache = self.direct.lock().unwrap_or_else(|e| e.into_inner());
        // an older generation's entries can't match again: drop them so reloads don't pile up
        cache.retain(|(k, _)| k.1 == generation);
        if let Some((_, t)) = cache.iter().find(|(k, _)| *k == key) {
            return t.clone();
        }
        let t = self.build_direct(dest, intent, bpc).map(Arc::new);
        cache.push((key, t.clone()));
        t
    }

    fn build_direct(&self, dest: &IccProfile, intent: Intent, bpc: bool) -> Option<Direct> {
        let d = &dest.profile;
        let Some(linear) = linear_rgb(d, intent) else {
            let to_linear = transform(&self.profile, d, intent)?;
            return Some(Direct { to_linear, to_dest: None, black: 0.0, bpc_skipped: bpc && self.kind == ProfileKind::Cmyk });
        };
        let to_linear = transform(&self.profile, &linear, intent)?;
        // `linear` has the white of `d`, so an absolute conversion ends with a relative one.
        let to_dest = transform(&linear, d, if intent == Intent::AbsoluteColorimetric { Intent::RelativeColorimetric } else { intent })?;
        // The source black: black sent into the profile and read back, as lcms finds it for an
        // output profile with Relative Colorimetric ([`Self::black_device`]), made neutral. Without a
        // measurement, colors convert with `intent` all the same, uncompensated.
        let black = if bpc { self.source_black_luminance(&linear, &to_linear, intent) } else { Some(0.0) };
        Some(Direct { to_linear, to_dest: Some(to_dest), black: black.unwrap_or(0.0), bpc_skipped: black.is_none() })
    }

    /// Device values of this profile → device values of `dest`, a profile of the same model,
    /// converted with `intent` through ProPhoto RGB rather than sRGB, so colours outside sRGB
    /// keep their place. When requested and measurable, black-point compensation maps the source's
    /// black onto the destination's black. Returns `None` for incompatible models or values, or
    /// when the color transform fails.
    pub fn to_same_model_of(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<Vec<f32>> {
        if dest.kind != self.kind {
            return None;
        }
        self.to_model_of(dest, v, intent, bpc).map(|(values, _)| values)
    }

    /// Device values of this profile separated into `dest` through the same wide-gamut
    /// connection space used for same-model conversions, with compensation when measurable.
    pub fn to_cmyk_of(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<[f32; 4]> {
        self.to_cmyk_of_with_status(dest, v, intent, bpc).map(|(inks, _)| inks)
    }

    pub(super) fn to_cmyk_of_with_status(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<([f32; 4], bool)> {
        if dest.kind != ProfileKind::Cmyk {
            return None;
        }
        let (values, bpc_skipped) = self.to_model_of(dest, v, intent, bpc)?;
        Some((values.try_into().ok()?, bpc_skipped))
    }

    fn to_model_of(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<(Vec<f32>, bool)> {
        if v.len() != self.channels() {
            return None;
        }
        let bpc = bpc && intent != Intent::AbsoluteColorimetric;
        let generation = profiles_generation();
        let key = (dest.id, generation, intent_index(intent), bpc);
        let t = {
            let mut cache = self.same_model.lock().unwrap_or_else(|e| e.into_inner());
            cache.retain(|(k, _)| k.1 == generation);
            match cache.iter().find(|(k, _)| *k == key) {
                Some((_, t)) => t.clone(),
                None => {
                    let t = self.build_model_transform(dest, intent, bpc).map(Arc::new);
                    cache.push((key, t.clone()));
                    t
                }
            }
        }?;
        let mut lin = [0.0f32; 3];
        eval(&t.into, v, &mut lin)?;
        let [from, to] = t.black.unwrap_or_default();
        let lin = remap_black(lin, from, to).map(unit);
        let mut out = vec![0.0f32; dest.channels()];
        eval(&t.out_of, &lin, &mut out)?;
        Some((out.into_iter().map(unit).collect(), t.black.is_none()))
    }

    fn build_model_transform(&self, dest: &IccProfile, intent: Intent, bpc: bool) -> Option<SameModel> {
        let linear = linear_rgb(&rgb_space(super::PROPHOTO_RGB)?, intent)?;
        let into = transform(&self.profile, &linear, intent)?;
        let out_of = transform(&linear, &dest.profile, intent)?;
        let black = if bpc { self.model_black_points(dest, &linear, [into.as_ref(), out_of.as_ref()], intent) } else { Some([0.0; 2]) };
        Some(SameModel { into, out_of, black })
    }

    /// The black-point luminances of this profile and of `dest` for `intent`, measured with the
    /// transforms into the `linear` space and out of it. That of a profile whose perceptual table
    /// stands in place of the one for `intent` is 0, which leaves its side uncompensated. Where colors
    /// go through the colorants and curves of a profile, its black is that of those, whatever tables it
    /// has for other intents.
    fn model_black_points(&self, dest: &IccProfile, linear: &Profile, [into, out_of]: [&Transform; 2], intent: Intent) -> Option<[f32; 2]> {
        let source_black = self.source_black_luminance(linear, into, intent)?;
        if dest.perceptual_in_place(intent, false) {
            return Some([source_black, 0.0]);
        }
        if self.kind != ProfileKind::Cmyk
            && dest.kind == ProfileKind::Cmyk
            && matches!(intent, Intent::Perceptual | Intent::Saturation)
            && dest.compensates_black(intent)
        {
            // The generated table expects zero at the source endpoint. Keep the source normalization.
            return Some([source_black, 0.0]);
        }
        if matches!(intent, Intent::Perceptual | Intent::Saturation) && has_table(&dest.profile, intent, false) {
            // Two version 4 presses share the reference medium's black, whatever they print.
            let press = self.kind == ProfileKind::Cmyk && self.profile.version.0 >= 4 && has_table(&self.profile, intent, true);
            let source_black = if press { REFERENCE_MEDIUM_BLACK } else { source_black };
            return Some([source_black, dest.table_black_luminance(linear, out_of)?]);
        }
        let (dest_black, back) = match dest.colorants_beside_tables(intent, false) {
            Some(colorants) => (gray_device(&colorants, 0.0, intent)?, transform(&colorants, linear, intent)?),
            None => (dest.black_device()?, transform(&dest.profile, linear, intent)?),
        };
        let dest_black = black_luminance(&dest_black, linear, back.as_ref())?;
        // The press's black is that of a colorimetric table which keeps the lightness of the
        // midtones. One which does not starts elsewhere, if it has shadows to tell where.
        if dest.kind == ProfileKind::Cmyk
            && let Some(shown) = dest.printed_ramp(linear, out_of)
            && !straight_midtones(&shown)?
        {
            return Some([source_black, shadow_start(shown, COLORIMETRIC_SHADOWS).map_or(dest_black, luminance_of)]);
        }
        Some([source_black, dest_black])
    }

    /// The luminance of the black that this profile's perceptual or saturation table, which `out_of`
    /// the `linear` space separates with, is made for. A version 4 table is taken to have the black
    /// of the ICC specification's reference medium, for saturation as well, as LittleCMS does. For
    /// an earlier one it is where the lightness of the [`Self::printed_ramp`] starts to rise. The
    /// darkest ink is no measure of it, as a table may compress the shadows down to L* 0 into the
    /// inks it has. `None` when a table gives no number or no rising ramp.
    fn table_black_luminance(&self, linear: &Profile, out_of: &Transform) -> Option<f32> {
        if self.profile.version.0 >= 4 {
            return Some(REFERENCE_MEDIUM_BLACK);
        }
        shadow_start(self.printed_ramp(linear, out_of)?, COMPRESSED_SHADOWS).map(luminance_of)
    }

    /// The L* at which each gray of the ramp of [`ramp_lightness`] is printed: separated `out_of`
    /// the `linear` space with a table of this profile, and read back colorimetrically. A gray
    /// printed lighter than a lighter gray is noise, and gets the lightness of that one. `None` when
    /// a table gives no number.
    fn printed_ramp(&self, linear: &Profile, out_of: &Transform) -> Option<[f32; RAMP]> {
        let back = transform(&self.profile, linear, Intent::RelativeColorimetric)?;
        let mut inks = vec![0.0f32; self.channels()];
        let mut shown = [0.0f32; RAMP];
        for (i, shown) in shown.iter_mut().enumerate() {
            eval(out_of, &[luminance_of(ramp_lightness(i)); 3], &mut inks)?;
            if !inks.iter().all(|v| v.is_finite()) {
                return None;
            }
            *shown = lab::xyz_to_lab([0.0, luminance(&inks, linear, &back)?, 0.0]).l;
        }
        let mut lightest = f32::INFINITY;
        for l in shown.iter_mut().skip(1).rev() {
            lightest = lightest.min(*l);
            *l = lightest;
        }
        Some(shown)
    }

    /// The luminance of this profile's black, which `into` takes into the `linear` space with `intent`.
    /// 0, which leaves it uncompensated, when the perceptual table stands in place of the one for
    /// `intent`, and `None` when it can't be measured. The black of colors that go through the
    /// colorants and curves is the device color that those give for black.
    fn source_black_luminance(&self, linear: &Profile, into: &Transform, intent: Intent) -> Option<f32> {
        if self.perceptual_in_place(intent, true) {
            return Some(0.0);
        }
        let (source_black, forward_only) = match self.colorants_beside_tables(intent, true) {
            Some(colorants) => (gray_device(&colorants, 0.0, intent), transform(Builtin::Srgb.profile(), &colorants, intent).is_none()),
            None => (self.black_device(), self.inverse_xf(Intent::RelativeColorimetric).is_none()),
        };
        let zero = [0.0; 3];
        let values = match source_black.as_deref() {
            Some(values) => values,
            // Forward-only RGB and gray profiles define device black at zero.
            None if matches!(self.kind, ProfileKind::Rgb | ProfileKind::Gray) && forward_only => &zero[..self.channels()],
            None => return None,
        };
        black_luminance(values, linear, into)
    }

    /// A matrix ICC profile with this RGB profile's primaries and media white and the standard sRGB
    /// tone curve. It uses an XYZ connection space and is input class unless the source is display class.
    /// Returns `None` for non-RGB profiles, profiles with missing or noninvertible colorants, or
    /// profiles with sRGB's primaries ([`Self::has_srgb_primaries`]).
    pub fn with_srgb_curve(&self) -> Option<Vec<u8>> {
        let matrix = self.profile.matrix.filter(|_| self.kind == ProfileKind::Rgb)?;
        craft_cms::math::invert(&matrix)?;
        if self.has_srgb_primaries() {
            return None;
        }
        let mut profile = Builtin::Srgb.profile().clone();
        profile.matrix = Some(matrix);
        profile.chad = self.profile.chad;
        profile.white_point = self.profile.white_point;
        profile.class = if self.profile.class == ProfileClass::Display { ProfileClass::Display } else { ProfileClass::Input };
        profile.pcs = Pcs::Xyz;
        Some(encode(&labelled(profile, &format!("{} (sRGB curve)", self.name))))
    }

    /// Whether this is an RGB profile with colorants whose media white matches sRGB's and whose full
    /// primary mixes differ from sRGB's by less than half an 8-bit step.
    pub fn has_srgb_primaries(&self) -> bool {
        let srgb = Builtin::Srgb.profile();
        let (Some(matrix), Some(own)) = (self.profile.matrix.filter(|_| self.kind == ProfileKind::Rgb), srgb.matrix) else { return false };
        // A channel near 0 moves the most, and it does so in the full mixes of the primaries.
        let mix = |m: &[[f64; 3]; 3], bits: usize| {
            lab::xyz_to_srgb_unclipped(m.map(|row| (0..3).filter(|i| (bits >> i) & 1 == 1).map(|i| row[i]).sum::<f64>() as f32))
        };
        self.profile.white_point.into_iter().zip(srgb.white_point).all(|(a, b)| (a - b).abs() < 1e-4)
            && (1..8).all(|bits| mix(&matrix, bits).iter().zip(mix(&own, bits)).all(|(a, b)| (a - b).abs() < 0.5 / 255.0))
    }

    /// Whether colors convert out of this profile and into it with the relative colorimetric intent,
    /// as those of a working space do (checked at registration).
    pub fn usable(&self) -> bool {
        self.converts_to_srgb() && self.inverse_xf(Intent::RelativeColorimetric).is_some()
    }

    /// Whether colors convert out of this profile with the relative colorimetric intent, as those of
    /// an image that embeds it do.
    pub fn converts_to_srgb(&self) -> bool {
        self.to_xf(Intent::RelativeColorimetric).is_some()
    }

    /// The tags of the colorimetric tables that ICC.1:2022, 8.5.2, requires of a CMYK output profile
    /// and that this one lacks: `A2B1`, from inks to colors, and `B2A1`, from colors to inks. Empty
    /// for a profile of another class or color model.
    pub fn missing_output_tables(&self) -> Vec<&'static str> {
        let press = self.kind == ProfileKind::Cmyk && self.profile.class == ProfileClass::Output;
        let tables = [("A2B1", &self.profile.a2b[1]), ("B2A1", &self.profile.b2a[1])];
        tables.into_iter().filter(|(_, table)| press && table.is_none()).map(|(tag, _)| tag).collect()
    }

    /// Whether it is an input, display, output or color space profile. Device link, abstract and
    /// named color profiles are not.
    pub fn device_or_color_space(&self) -> bool {
        matches!(self.profile.class, ProfileClass::Input | ProfileClass::Display | ProfileClass::Output | ProfileClass::ColorSpace)
    }

    /// Whether the file carries a description, which names the profile when no name is given.
    pub(super) fn described(&self) -> bool {
        description(&self.profile).is_some()
    }
}

/// The device values of profile `p` that the sRGB `gray` converts to with `intent`. `None` when it
/// doesn't, and when a malformed table gives values that aren't numbers, which aren't limited to 0 here.
fn gray_device(p: &Profile, gray: f32, intent: Intent) -> Option<Vec<f32>> {
    let mut dst = vec![0.0f32; p.channels()];
    // Exactly: sampled curves limit what isn't a number as well.
    let options = TransformOptions { intent: cms_intent(intent), bpc: false, precise_float: false };
    let xf = Transform::exact_with_options(Builtin::Srgb.profile(), p, options).ok()?;
    eval(&xf, &[gray; 3], &mut dst)?;
    dst.iter().all(|v| v.is_finite()).then(|| dst.into_iter().map(unit).collect())
}

/// The luminance of the device `values` that `xf` takes into the `linear` space, when it is a number.
fn luminance(values: &[f32], linear: &Profile, xf: &Transform) -> Option<f32> {
    let mut lin = [0.0f32; 3];
    eval(xf, values, &mut lin)?;
    let [_, [r, g, b], _] = linear.matrix?.map(|row| row.map(|v| v as f32));
    Some(lin[0] * r + lin[1] * g + lin[2] * b).filter(|lum| lum.is_finite())
}

fn black_luminance(values: &[f32], linear: &Profile, xf: &Transform) -> Option<f32> {
    luminance(values, linear, xf).map(|lum| lum.clamp(0.0, 0.5))
}

/// The luminance of black on the reference medium of the perceptual intent of ICC version 4
/// profiles (ICC.1:2010, 6.3.4.4).
const REFERENCE_MEDIUM_BLACK: f32 = 0.003_473_1;

/// How many grays the ramp of [`IccProfile::printed_ramp`] has.
const RAMP: usize = 256;

/// The part of a ramp's range that counts as its shadows ([`shadow_start`]): in a table which
/// compresses them, as perceptual and saturation ones do, and in a colorimetric one.
const COMPRESSED_SHADOWS: std::ops::Range<f64> = 0.03..0.25;
const COLORIMETRIC_SHADOWS: std::ops::Range<f64> = 0.1..0.5;

/// The L* of gray `i` of the ramp, from 0 to 100.
fn ramp_lightness(i: usize) -> f32 {
    i as f32 * 100.0 / (RAMP - 1) as f32
}

/// The luminance of the neutral of lightness `l`.
fn luminance_of(l: f32) -> f32 {
    let [_, y, _] = lab::lab_to_xyz(lab::Lab::new(l, 0.0, 0.0));
    y
}

/// Whether a table prints the grays above the darkest fifth of its range within L* 4 of the ones
/// asked for, when it prints the gray of [`ramp_lightness`] `i` at L* `shown[i]`. `None` when the
/// ramp does not rise before white, which is the paper's in any table.
fn straight_midtones(shown: &[f32; RAMP]) -> Option<bool> {
    let [darkest, .., light, white] = *shown;
    let shadows = darkest + 0.2 * (white - darkest);
    let kept = |(i, l): (usize, &f32)| ramp_lightness(i) <= shadows || (ramp_lightness(i) - l).abs() < 4.0;
    (light - darkest > 1.0).then(|| shown.iter().enumerate().all(kept))
}

/// The L*, from 0 to 50, at which a ramp of grays leaves its darkest lightness, when the gray of
/// [`ramp_lightness`] `i` is printed at L* `shown[i]`: where a quadratic curve fitted to the
/// `shadows`, a part of the ramp's range, starts, so that noise and a rounded corner at black do not
/// count. `None` when the ramp does not rise, or has too few grays there to fit a curve to.
fn shadow_start(shown: [f32; RAMP], shadows: std::ops::Range<f64>) -> Option<f32> {
    let [darkest, .., white] = shown;
    if darkest >= white {
        return None;
    }
    // Sums of x^n and of x^n·y over the shadows, for the normal equations of y = c + b·x + a·x².
    // L* counts from 0 to 1 here.
    let (mut points, mut x_sums, mut y_sums) = (0, [0.0f64; 5], [0.0f64; 3]);
    for (i, l) in shown.into_iter().enumerate() {
        let (x, y) = (f64::from(ramp_lightness(i)) / 100.0, f64::from((l - darkest) / (white - darkest)));
        if shadows.contains(&y) {
            points += 1;
            let powers = [1.0, x, x * x, x * x * x, x * x * x * x];
            x_sums.iter_mut().zip(powers).for_each(|(sum, power)| *sum += power);
            y_sums.iter_mut().zip(powers).for_each(|(sum, power)| *sum += power * y);
        }
    }
    if points < 4 {
        return None;
    }
    let [s0, s1, s2, s3, s4] = x_sums;
    let columns = [[s0, s1, s2], [s1, s2, s3], [s2, s3, s4]];
    let determinant =
        |[p, q, r]: [[f64; 3]; 3]| p[0] * (q[1] * r[2] - q[2] * r[1]) - p[1] * (q[0] * r[2] - q[2] * r[0]) + p[2] * (q[0] * r[1] - q[1] * r[0]);
    let [k0, k1, k2] = columns;
    let whole = determinant(columns);
    let [c, b, a] = [[y_sums, k1, k2], [k0, y_sums, k2], [k0, k1, y_sums]].map(|m| determinant(m) / whole);
    // The rising side of the curve crosses 0 at the start. A curve that only comes near 0, as one
    // fitted to shadows that rise slowly at first may, starts at its lowest point: the root is 0.
    let root = (b * b - 4.0 * a * c).max(0.0).sqrt();
    // Both forms are the same number: each is exact where the other subtracts nearly equal ones,
    // and the first holds for a straight line too.
    let start = if b >= 0.0 { -2.0 * c / (b + root) } else { (root - b) / (2.0 * a) };
    Some(start).filter(|start| start.is_finite()).map(|start| (start * 100.0).clamp(0.0, 50.0) as f32)
}

/// Ramps whose lightness starts to rise at a known gray.
#[test]
fn a_ramp_starts_where_its_lightness_starts_to_rise() {
    let measured = |shown: &dyn Fn(f32) -> f32| shadow_start(std::array::from_fn(|i| shown(ramp_lightness(i))), COMPRESSED_SHADOWS);
    let ramp = |shown: &dyn Fn(f32) -> f32| measured(shown).unwrap();
    let line = |l: f32| 10.0 + 90.0 * ((l - 16.0) / 84.0).max(0.0);
    assert!((ramp(&line) - 16.0).abs() < 0.01, "{}", ramp(&line));
    // Curves whose other end is at L* -20, 5 and 16: from steep at black to flat there.
    for end in [-20.0f32, 5.0, 16.0] {
        let curve = |l: f32| if l < 16.0 { 10.0 } else { 10.0 + 90.0 * (l - 16.0) * (l - end) / (84.0 * (100.0 - end)) };
        assert!((ramp(&curve) - 16.0).abs() < 0.1, "{}", ramp(&curve));
    }
    // A rounded corner at black does not move the start.
    let rounded = |l: f32| if l < 18.0 { 10.0 + 2.0 * (l / 18.0).powi(8) } else { line(l) };
    assert!((ramp(&rounded) - 16.0).abs() < 0.3, "{}", ramp(&rounded));
    // Shadows that rise too slowly for the fitted curve to reach 0 start after the first ones do,
    // not at L* 0.
    let slow = ramp(&|l| 10.0 + 90.0 * ((l - 16.0) / 84.0).max(0.0).powi(3));
    assert!(slow > 16.0 && slow < 50.0, "{slow}");
    // The shadows of the whole ramp are compressed: it rises from the first gray on.
    assert!(ramp(&|l| 15.0 + 0.85 * l) < 0.01);
    // No ramp to measure.
    assert_eq!(measured(&|_| 40.0), None);
    assert_eq!(measured(&|l| 100.0 - l), None);
    // One step from black to white leaves no shadows to fit.
    assert_eq!(measured(&|l| if l < 60.0 { 0.0 } else { 100.0 }), None);
    // Printed white from L* 90 on, but light grays only from L* 70: no black is lighter than L* 50.
    assert_eq!(ramp(&|l| ((l - 70.0) * 5.0).clamp(0.0, 100.0)), 50.0);
}

/// Midtones are straight up to L* 4 off, and shadows whatever they are.
#[test]
fn midtones_near_the_grays_asked_for_are_straight() {
    let straight = |shown: &dyn Fn(f32) -> f32| straight_midtones(&std::array::from_fn(|i| shown(ramp_lightness(i))));
    // The darkest fifth of the range ends at L* 29.6.
    let ramp = |corner: f32, off: f32| {
        move |l: f32| {
            if l < corner {
                12.0
            } else if (50.0..70.0).contains(&l) {
                l + off
            } else {
                l
            }
        }
    };
    assert_eq!(straight(&ramp(12.0, 0.0)), Some(true));
    assert_eq!(straight(&ramp(12.0, 3.9)), Some(true));
    for off in [4.1, -4.1] {
        assert_eq!(straight(&ramp(12.0, off)), Some(false), "{off}");
    }
    assert_eq!(straight(&ramp(29.0, 0.0)), Some(true));
    assert_eq!(straight(&ramp(31.0, 0.0)), Some(false));
    assert_eq!(straight(&|l| if l < 100.0 { 40.0 } else { l }), None);
}

/// Whether profile `p` has a table of its own for `intent`: of the tables that take colors out of the
/// profile with `out`, else of those that take them into it.
fn has_table(p: &Profile, intent: Intent, out: bool) -> bool {
    let tables = if out { &p.a2b } else { &p.b2a };
    tables.iter().any(Option::is_some) && p.supports_intent(cms_intent(intent), out)
}

/// The colorants of RGB profile `p` with linear tone curves; `None` when colors don't convert into
/// `p` with `intent` through its colorants and tone curves, but through a table, or not at all.
fn linear_rgb(p: &Profile, intent: Intent) -> Option<Profile> {
    let by_table = has_table(p, intent, false) || p.b2a[0].is_some();
    if p.color_space != ColorSpace::Rgb || p.matrix.is_none() || p.trc.is_none() || by_table {
        return None;
    }
    let mut linear = p.clone();
    linear.trc = Some([Curve::Identity, Curve::Identity, Curve::Identity]);
    (linear.a2b, linear.b2a) = Default::default();
    Some(linear.with_encoded_bytes())
}

fn remap_black(linear: [f32; 3], from: f32, to: f32) -> [f32; 3] {
    if from > 0.0 || to > 0.0 { linear.map(|x| to + (x - from) * (1.0 - to) / (1.0 - from)) } else { linear }
}

#[test]
fn generic_cmyk_separates_when_a_cached_source_black_measurement_failed() {
    use super::{Cms, ColorSettings, DISPLAY_P3, icc_bytes};

    let source = IccProfile::from_bytes(None, &icc_bytes(DISPLAY_P3).unwrap()).unwrap();
    let intent = Intent::RelativeColorimetric;
    let sample = [0.1, 0.75, 0.4];
    let cms = Cms::default();
    let uncompensated = Cms::new(&ColorSettings { bpc: false, ..ColorSettings::default() }).unwrap();
    let expected = uncompensated.profile_to_cmyk(&source, &sample, intent).unwrap();

    // Exercise the cached failure without relying on the transform library to emit nonfinite black.
    source.source_black[intent_index(intent)].set(None).unwrap();
    assert_eq!(cms.profile_to_cmyk_with_status(&source, &sample, intent), Some((expected, true)));
    assert_eq!(uncompensated.profile_to_cmyk_with_status(&source, &sample, intent), Some((expected, false)));
    assert!(!cms.profile_to_cmyk_with_status(&source, &sample, Intent::Saturation).unwrap().1);
}

/// The primaries and tone curves of built-in RGB space `name`. Read back from its file, whose
/// numbers are rounded, so the space converts as a copy of it loaded from disk does.
fn rgb_space(name: &str) -> Option<Profile> {
    let space = match name {
        super::WIDE_GAMUT_RGB => Builtin::AdobeRgbCompat,
        super::DISPLAY_P3 => Builtin::DisplayP3,
        super::PROPHOTO_RGB => Builtin::ProPhotoCompat,
        super::SRGB => Builtin::Srgb,
        _ => return None,
    };
    Profile::parse(&space.profile().to_bytes()).ok()
}

/// Built-in RGB working spaces from `craft-cms`'s standard primaries. Each is the profile
/// [`builtin_rgb_bytes`] writes, so an image tagged with that file is in the working space.
pub fn builtin_rgb(name: &str) -> Option<IccProfile> {
    IccProfile::from_profile(Some(name.to_string()), labelled(rgb_space(name)?, name)).ok()
}

/// Built-in RGB space `name` as an ICC file, under its name here.
pub(super) fn builtin_rgb_bytes(name: &str) -> Result<Vec<u8>, CmsError> {
    Ok(encode(&labelled(rgb_space(name).ok_or_else(|| CmsError::UnknownProfile(name.into()))?, name)))
}

/// Encode `p` as an ICC file. craft-cms fixes the creation date, so exports are reproducible, and
/// starts every tag on a 4-byte boundary (#1584).
pub(super) fn encode(p: &Profile) -> Vec<u8> {
    p.to_bytes().to_vec()
}

/// The copyright text of profiles made here: they carry no copyright claim.
pub(super) const NO_COPYRIGHT: &str = "No copyright, use freely";

/// Profiles made here carry their name and no copyright claim.
fn labelled(mut p: Profile, name: &str) -> Profile {
    p.description = name.into();
    p.copyright = NO_COPYRIGHT.into();
    p.with_encoded_bytes()
}

/// A CMYK output profile sampled from a conversion: `to_lab` (CMYK → media-relative Lab), and
/// Lab → CMYK as `mapped` (gamut-mapped, with black-point compensation) for the perceptual and
/// saturation intents and `colorimetric` (the colorimetric inverse of `to_lab`) for the
/// colorimetric intents and the gamut tag. It carries every tag ICC.1 requires of an output
/// profile (Windows rejects a CMYK profile without them, so Photos couldn't show a CMYK TIFF that
/// embedded one, #2707). The media white point is `paper` (absolute XYZ, D50), which the
/// ICC-absolute colorimetric intent reproduces.
pub(super) fn cmyk_profile(
    name: &str,
    paper: [f32; 3],
    copyright: &str,
    to_lab: impl Fn([f32; 4]) -> lab::Lab,
    mapped: impl Fn(lab::Lab) -> [f32; 4],
    colorimetric: impl Fn(lab::Lab) -> [f32; 4],
) -> Result<Profile, CmsError> {
    let lab_of = |[l, a, b]: [f32; 3]| lab::Lab::new(l, a, b);
    let to_lab = |inks| {
        let lab = to_lab(inks);
        [lab.l, lab.a, lab.b]
    };
    synth::cmyk_output_profile(name, copyright, paper.map(f64::from), to_lab, |l| mapped(lab_of(l)), |l| colorimetric(lab_of(l)))
        .map_err(|e| CmsError::BadProfile(e.to_string()))
}

/// The grey space of greyscale exports: sRGB's tone curve, D50 white.
pub(super) fn gray_profile(name: &str) -> Profile {
    labelled(Builtin::SGray.profile().clone(), name)
}

/// The first tag signature the tag table of ICC `bytes` lists twice, which the ICC
/// specification forbids: which of them counts depends on the parser. A table it can't read is
/// left to the parser.
pub(crate) fn repeated_tag(bytes: &[u8]) -> Option<u32> {
    let tags = be32(bytes, 128)?;
    let mut seen = std::collections::HashSet::new();
    for i in 0..tags {
        let sig = u32::try_from(be32(bytes, i.checked_mul(12)?.checked_add(132)?)?).ok()?;
        if !seen.insert(sig) {
            return Some(sig);
        }
    }
    None
}

/// Most bytes of UTF-16 the localized names (`mluc` tags) of a profile may take together.
const MAX_LOCALIZED_TEXT: usize = 1 << 20;

/// Whether the localized-name records of the `mluc` tags in ICC `bytes` take at most
/// [`MAX_LOCALIZED_TEXT`] together. Records may all point at the same bytes, so a reader that copies
/// each, as those that open an export may, could need gigabytes for a profile under a megabyte. A
/// table it can't read is left to the parser to refuse.
pub(crate) fn localized_text_fits(bytes: &[u8]) -> bool {
    let Some(tags) = be32(bytes, 128) else { return true };
    let mut total = 0usize;
    for i in 0..tags {
        let Some(entry) = i.checked_mul(12).and_then(|e| e.checked_add(132)) else { return false };
        let (Some(offset), Some(size)) = (be32(bytes, entry + 4), be32(bytes, entry + 8)) else { break };
        let Some(tag) = offset.checked_add(size).and_then(|end| bytes.get(offset..end)) else { continue };
        if !tag.starts_with(b"mluc") {
            continue;
        }
        let records = be32(tag, 8).unwrap_or(0);
        for r in 0..records {
            // Each record's header: language, country, length, offset.
            let Some(length) = r.checked_mul(12).and_then(|h| be32(tag, h + 16 + 4)) else { break };
            // Each record counts its 12-byte header too: records of length 0 are not free, so
            // many tags pointing at one `mluc` can't make this loop quadratic.
            total = total.saturating_add(length).saturating_add(12);
            if total > MAX_LOCALIZED_TEXT {
                return false;
            }
        }
    }
    true
}

#[test]
fn compensated_srgb_separation_caches_with_the_destination_profile() {
    let source = super::builtin_rgb_cache(super::SRGB).unwrap();
    let bytes = super::icc_bytes(super::GENERIC_CMYK).unwrap();
    let destination = IccProfile::from_bytes(None, &bytes).unwrap();
    let id = destination.cache_id();
    assert!(destination.from_srgb_with_bpc([0.0, 0.0, 1.0], Intent::RelativeColorimetric, true).is_some());
    assert!(destination.from_srgb_bpc[intent_index(Intent::RelativeColorimetric)].get().is_some(), "the destination keeps its transform");
    assert!(
        source.same_model.lock().unwrap().iter().all(|(key, _)| key.0 != id),
        "the shared sRGB profile does not keep transforms for a destination profile"
    );
}
