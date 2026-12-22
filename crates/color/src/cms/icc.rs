//! ICC profiles through `craft-cms` (pure Rust): built-in RGB spaces and user-supplied `.icc` files,
//! and the profiles exports embed ([`encode_builtin`]), written in code from the CMS.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use craft_cms::pipeline::Stage;
use craft_cms::profile::Lut;
use craft_cms::{Builtin, ColorSpace, Curve, Intent as CmsIntent, Profile, ProfileClass, Transform, TransformOptions, synth};
use sha2::{Digest, Sha256};

use super::{CmsError, Intent, ProfileKind, lab, profiles_generation};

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

/// How a transform evaluates profiles that convert through tables of their own.
#[derive(Clone, Copy, PartialEq)]
enum Lookup {
    /// Exactly. Needed next to a linear-light connection space, where a lookup table over the
    /// whole transform gives neighbouring shadows the same result.
    Exact,
    /// Through a lookup table over the whole transform, for many pixels: about three times as
    /// fast, within about one 8-bit step from CMYK to sRGB.
    Table,
}

/// The transform from `src` to `dst` without black-point compensation, which this module applies
/// itself. Matrix profiles convert through their sampled curves, which lose nothing visible.
/// `None` when either profile has no table for `intent`, where craft-cms would use the
/// perceptual one.
fn transform(src: &Profile, dst: &Profile, intent: Intent, lookup: Lookup) -> Xf {
    let intent = cms_intent(intent);
    if !src.supports_intent(intent, true) || !dst.supports_intent(intent, false) {
        return None;
    }
    let options = TransformOptions { intent, bpc: false, precise_float: false };
    let matrix = |p: &Profile| p.is_matrix_shaper() && p.b2a.iter().all(Option::is_none);
    if lookup == Lookup::Table || (matrix(src) && matrix(dst)) {
        Transform::with_options(src, dst, options)
    } else {
        Transform::exact_with_options(src, dst, options)
    }
    .ok()
    .map(Arc::new)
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

/// A parsed ICC profile plus lazily-built transforms to/from sRGB.
pub struct IccProfile {
    pub name: String,
    /// Unique to this instance: never reused, unlike its name or address.
    id: u64,
    pub kind: ProfileKind,
    /// The file it was loaded from (empty for profiles made in code).
    source: Vec<u8>,
    identity: OnceLock<String>,
    /// Whether this holds the paper and tables of the built-in CMYK space it is named after.
    generated_cmyk: OnceLock<bool>,
    /// The source black in linear ProPhoto, measured with each intent's transform.
    source_black: [OnceLock<Option<f32>>; 4],
    catalog_lifetime: CatalogLifetime,
    profile: Profile,
    to_srgb: [OnceLock<Xf>; 4],
    /// As `to_srgb`, for [`Self::to_srgb_pixels`].
    to_srgb_pixels: [OnceLock<Xf>; 4],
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
}

impl std::fmt::Debug for IccProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IccProfile").field("name", &self.name).field("kind", &self.kind).finish()
    }
}

/// The profile's description, if it has one.
fn description(p: &Profile) -> Option<String> {
    Some(p.description.trim_matches(char::from(0)).trim().to_string()).filter(|s| !s.is_empty())
}

/// Whether two profiles have the same media white and convert through the same tables. Curves that
/// change nothing don't count.
fn same_tables(a: &Profile, b: &Profile) -> bool {
    let same = |a: &Option<Lut>, b: &Option<Lut>| match (a, b) {
        (Some(a), Some(b)) => {
            let working = |s: &&Stage| !matches!(s, Stage::Curves(curves) if curves.iter().all(Curve::is_identity));
            a.kind == b.kind && a.stages.iter().filter(working).eq(b.stages.iter().filter(working))
        }
        (None, None) => true,
        _ => false,
    };
    a.white_point == b.white_point && a.a2b.iter().zip(&b.a2b).chain(a.b2a.iter().zip(&b.b2a)).all(|(a, b)| same(a, b))
}

impl IccProfile {
    /// The identity of this immutable parsed profile, independent of its registry name.
    pub(super) fn cache_id(&self) -> u64 {
        self.id
    }

    pub fn from_profile(name: Option<String>, profile: Profile) -> Result<Self, CmsError> {
        let kind = match profile.color_space {
            ColorSpace::Rgb => ProfileKind::Rgb,
            ColorSpace::Cmyk => ProfileKind::Cmyk,
            ColorSpace::Gray => ProfileKind::Gray,
            other => return Err(CmsError::Unsupported(format!("profile colour space {other:?} is not RGB, CMYK or Gray"))),
        };
        let name = name.or_else(|| description(&profile)).unwrap_or_else(|| format!("Untitled {kind:?} profile"));
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Ok(Self {
            name,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            kind,
            source: Vec::new(),
            identity: OnceLock::new(),
            generated_cmyk: OnceLock::new(),
            source_black: Default::default(),
            catalog_lifetime: CatalogLifetime(false),
            profile,
            to_srgb: Default::default(),
            to_srgb_pixels: Default::default(),
            from_srgb: Default::default(),
            from_srgb_bpc: Default::default(),
            direct: Mutex::new(Vec::new()),
            same_model: Mutex::new(Vec::new()),
        })
    }

    pub fn from_bytes(name: Option<String>, bytes: &[u8]) -> Result<Self, CmsError> {
        if !localized_text_fits(bytes) {
            return Err(CmsError::BadProfile(format!("its localized names take more than {} KB", MAX_LOCALIZED_TEXT >> 10)));
        }
        if let Some(tag) = repeated_tag(bytes) {
            return Err(CmsError::BadProfile(format!(
                "its tag table lists the `{}` tag more than once",
                String::from_utf8_lossy(&tag.to_be_bytes())
            )));
        }
        let p = Profile::parse(bytes).map_err(|e| CmsError::BadProfile(e.to_string()))?;
        Ok(Self { source: bytes.to_vec(), ..Self::from_profile(name, p)? })
    }

    pub(super) fn with_document_lifetime(mut self) -> Self {
        self.catalog_lifetime.0 = true;
        self
    }

    /// The profile as an ICC file: the bytes it was loaded from, else encoded.
    pub fn bytes(&self) -> Result<Vec<u8>, CmsError> {
        Ok(if self.source.is_empty() { encode(&self.profile) } else { self.source.clone() })
    }

    pub(super) fn identity(&self) -> &str {
        self.identity.get_or_init(|| {
            let digest = if self.source.is_empty() { Sha256::digest(encode(&self.profile)) } else { Sha256::digest(&self.source) };
            format!("icc:{digest:x}")
        })
    }

    /// Whether this is the profile generated for the built-in CMYK space `name`: its description,
    /// paper and tables. Not its bytes: files of earlier versions pack the same tables differently.
    pub(super) fn is_builtin_cmyk(&self, name: &str) -> bool {
        description(&self.profile).is_some_and(|d| d == name) && self.is_generated_cmyk()
    }

    fn is_generated_cmyk(&self) -> bool {
        *self.generated_cmyk.get_or_init(|| {
            self.kind == ProfileKind::Cmyk
                && description(&self.profile)
                    .filter(|name| super::BUILTIN_CMYK.contains(&name.as_str()))
                    .and_then(|name| super::builtin_icc_bytes(&name).ok())
                    .and_then(|bytes| Profile::parse(&bytes).ok())
                    .is_some_and(|generated| same_tables(&self.profile, &generated))
        })
    }

    /// The generated perceptual and saturation tables already map zero to press black.
    fn has_generated_cmyk_tables(&self) -> bool {
        !self.source.is_empty() && self.is_generated_cmyk()
    }

    fn channels(&self) -> usize {
        match self.kind {
            ProfileKind::Cmyk => 4,
            ProfileKind::Gray => 1,
            ProfileKind::Rgb => 3,
        }
    }

    fn to_xf(&self, intent: Intent) -> Xf {
        self.to_srgb[intent_index(intent)].get_or_init(|| transform(&self.profile, Builtin::Srgb.profile(), intent, Lookup::Exact)).clone()
    }

    fn inverse_xf(&self, intent: Intent) -> Xf {
        self.from_srgb[intent_index(intent)].get_or_init(|| transform(Builtin::Srgb.profile(), &self.profile, intent, Lookup::Exact)).clone()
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
        xf.eval_fast(v, &mut dst).ok()?;
        Some(dst.map(|x| x.clamp(0.0, 1.0)))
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
        let xf = self.to_srgb_pixels[intent_index(intent)]
            .get_or_init(|| transform(&self.profile, Builtin::Srgb.profile(), intent, Lookup::Table))
            .clone()?;
        xf.convert_f32(v, n, dst, 3, false).ok()?;
        dst.iter_mut().for_each(|x| *x = x.clamp(0.0, 1.0));
        Some(())
    }

    /// sRGB → device values.
    pub fn from_srgb(&self, rgb: [f32; 3], intent: Intent) -> Option<Vec<f32>> {
        let xf = self.inverse_xf(intent)?;
        let mut dst = vec![0.0f32; self.channels()];
        xf.eval_fast(&rgb, &mut dst).ok()?;
        Some(dst.into_iter().map(|x| x.clamp(0.0, 1.0)).collect())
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
        transform.into.eval_fast(&rgb, &mut linear).ok()?;
        let [from, to] = transform.black.unwrap_or_default();
        let linear = remap_black(linear, from, to).map(|x| x.clamp(0.0, 1.0));
        let mut out = vec![0.0f32; self.channels()];
        transform.out_of.eval_fast(&linear, &mut out).ok()?;
        Some(out.into_iter().map(|x| x.clamp(0.0, 1.0)).collect())
    }

    /// Device values (RGB / CMYK / Gray, 0..1) → `dest`'s RGB, converted directly with `intent`:
    /// not through sRGB, so colours outside sRGB keep their place in a wider space. With `bpc`
    /// (and an intent other than absolute), this profile's black maps onto the destination's
    /// black (black-point compensation, the darkest ink the profile prints becoming RGB 0 rather
    /// than a dark grey). `None` when `dest` isn't RGB or no transform can be built.
    pub fn to_rgb_of(&self, dest: &IccProfile, v: &[f32], intent: Intent, bpc: bool) -> Option<[f32; 3]> {
        let t = self.direct_xf(dest, intent, bpc && intent != Intent::AbsoluteColorimetric)?;
        let mut src = v.to_vec();
        src.resize(self.channels(), 0.0);
        let mut lin = [0.0f32; 3];
        t.to_linear.eval_fast(&src, &mut lin).ok()?;
        let Some(to_dest) = &t.to_dest else { return Some(lin.map(|x| x.clamp(0.0, 1.0))) };
        if t.black > 0.0 {
            lin = lin.map(|x| (x - t.black) / (1.0 - t.black));
        }
        let lin = lin.map(|x| x.clamp(0.0, 1.0));
        let mut out = [0.0f32; 3];
        to_dest.eval_fast(&lin, &mut out).ok()?;
        Some(out.map(|x| x.clamp(0.0, 1.0)))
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
        xf.to_linear.eval_fast(v, &mut linear).ok()?;
        if !linear.iter().all(|v| v.is_finite()) {
            return None;
        }
        let p = &prophoto.profile;
        let mut bpc_skipped = false;
        if bpc && intent != Intent::AbsoluteColorimetric {
            match self.source_black[intent_index(intent)].get_or_init(|| self.source_black_luminance(p, xf.to_linear.as_ref())) {
                Some(black) => linear = remap_black(linear, *black, 0.0),
                None => bpc_skipped = true,
            }
        }
        let [r, g, b] = linear.map(f64::from);
        let xyz = p.matrix?.map(|[mr, mg, mb]| (r * mr + g * mg + b * mb) as f32);
        Some((lab::xyz_to_lab(xyz), bpc_skipped))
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
        let Some(linear) = linear_rgb(d) else {
            return Some(Direct { to_linear: transform(&self.profile, d, intent, Lookup::Exact)?, to_dest: None, black: 0.0 });
        };
        let to_linear = transform(&self.profile, &linear, intent, Lookup::Exact)?;
        let to_dest = transform(&linear, d, Intent::RelativeColorimetric, Lookup::Exact)?;
        // The source black: the darkest colour the profile reproduces, found as lcms does for an
        // output profile (black sent into the profile and read back), made neutral.
        let black = if bpc && self.kind == ProfileKind::Cmyk {
            let inks = self.from_srgb([0.0; 3], Intent::RelativeColorimetric)?;
            black_luminance(&inks, &linear, &to_linear)?
        } else {
            0.0
        };
        Some(Direct { to_linear, to_dest: Some(to_dest), black })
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
        t.into.eval_fast(v, &mut lin).ok()?;
        let [from, to] = t.black.unwrap_or_default();
        let lin = remap_black(lin, from, to).map(|x| x.clamp(0.0, 1.0));
        let mut out = vec![0.0f32; dest.channels()];
        t.out_of.eval_fast(&lin, &mut out).ok()?;
        Some((out.into_iter().map(|x| x.clamp(0.0, 1.0)).collect(), t.black.is_none()))
    }

    fn build_model_transform(&self, dest: &IccProfile, intent: Intent, bpc: bool) -> Option<SameModel> {
        let linear = linear_rgb(&rgb_space(super::PROPHOTO_RGB)?)?;
        let into = transform(&self.profile, &linear, intent, Lookup::Exact)?;
        let out_of = transform(&linear, &dest.profile, intent, Lookup::Exact)?;
        let black = if bpc { self.model_black_points(dest, &linear, into.as_ref(), intent) } else { Some([0.0; 2]) };
        Some(SameModel { into, out_of, black })
    }

    fn model_black_points(&self, dest: &IccProfile, linear: &Profile, into: &Transform, intent: Intent) -> Option<[f32; 2]> {
        let source_black = self.source_black_luminance(linear, into)?;
        if self.kind != ProfileKind::Cmyk
            && dest.kind == ProfileKind::Cmyk
            && matches!(intent, Intent::Perceptual | Intent::Saturation)
            && dest.has_generated_cmyk_tables()
        {
            // The generated table expects zero at the source endpoint. Keep the source normalization.
            return Some([source_black, 0.0]);
        }
        let dest_black = dest.from_srgb([0.0; 3], Intent::RelativeColorimetric)?;
        let back = transform(&dest.profile, linear, intent, Lookup::Exact)?;
        Some([source_black, black_luminance(&dest_black, linear, back.as_ref())?])
    }

    fn source_black_luminance(&self, linear: &Profile, into: &Transform) -> Option<f32> {
        let rel = Intent::RelativeColorimetric;
        let source_black = self.from_srgb([0.0; 3], rel);
        let zero = [0.0; 3];
        let values = match source_black.as_deref() {
            Some(values) => values,
            // Forward-only RGB and gray profiles define device black at zero.
            None if matches!(self.kind, ProfileKind::Rgb | ProfileKind::Gray) && self.inverse_xf(rel).is_none() => &zero[..self.channels()],
            None => return None,
        };
        black_luminance(values, linear, into)
    }

    /// Whether transforms can be built for this profile (checked at registration).
    pub fn usable(&self) -> bool {
        self.to_xf(Intent::RelativeColorimetric).is_some() && self.inverse_xf(Intent::RelativeColorimetric).is_some()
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

fn black_luminance(values: &[f32], linear: &Profile, xf: &Transform) -> Option<f32> {
    let mut lin = [0.0f32; 3];
    xf.eval_fast(values, &mut lin).ok()?;
    let [_, [r, g, b], _] = linear.matrix?.map(|row| row.map(|v| v as f32));
    let lum = lin[0] * r + lin[1] * g + lin[2] * b;
    lum.is_finite().then(|| lum.clamp(0.0, 0.5))
}

/// The colorants of RGB profile `p` with linear tone curves and no tables; `None` when `p` has no
/// colorants or tone curves.
fn linear_rgb(p: &Profile) -> Option<Profile> {
    if p.color_space != ColorSpace::Rgb || p.matrix.is_none() || p.trc.is_none() {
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

/// Built-in RGB working spaces from `craft-cms`'s standard primaries.
pub fn builtin_rgb(name: &str) -> Option<IccProfile> {
    IccProfile::from_profile(Some(name.to_string()), rgb_space(name)?).ok()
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
/// specification forbids. The parser reads every entry of the table, so a profile listing one
/// description, copyright or table tag thousands of times, each pointing at the same large data,
/// would decode and copy that data once per entry. A table it can't read is left to the parser.
pub(crate) fn repeated_tag(bytes: &[u8]) -> Option<u32> {
    let be32 = |at: usize| bytes.get(at..at.checked_add(4)?).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]));
    let tags = be32(128)? as usize;
    let mut seen = std::collections::HashSet::new();
    for i in 0..tags {
        let sig = be32(i.checked_mul(12)?.checked_add(132)?)?;
        if !seen.insert(sig) {
            return Some(sig);
        }
    }
    None
}

/// Most bytes of UTF-16 the localized names (`mluc` tags) of a profile may take together.
const MAX_LOCALIZED_TEXT: usize = 1 << 20;

/// Whether the localized-name records of the `mluc` tags in ICC `bytes` take at most
/// [`MAX_LOCALIZED_TEXT`] together. A parser copies each record into a string of its own, and records
/// may all point at the same bytes, so a profile under a megabyte could make it allocate
/// gigabytes. A table it can't read is left to the parser to refuse.
pub(crate) fn localized_text_fits(bytes: &[u8]) -> bool {
    let be32 = |b: &[u8], at: usize| b.get(at..at.checked_add(4)?).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as usize);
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
