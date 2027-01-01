//! Colour management: working spaces, RGB ↔ CMYK ↔ Lab conversions with rendering intents,
//! gamut checks and soft-proof transforms.
//!
//! * **RGB working spaces** are ICC matrix/shaper profiles via [`craft_cms`] (sRGB, Wide Gamut RGB
//!   (1998 primaries), Display P3, ProPhoto RGB) or user `.icc` files. Display output is sRGB;
//!   the desktop canvas converts it into the display's own profile last, in the app.
//! * **CMYK spaces:** [`GENERIC_CMYK`] is our own documented parametric press model
//!   ([`generic`]); [`FOGRA51_CMYK`] and [`FOGRA52_CMYK`] are the same model computed from
//!   Fogra's published characterization data ([`measured`]); [`DEVICE_CMYK`] is the old
//!   profile-free formula (kept for exact legacy numbers);
//!   any CMYK `.icc` the user loads goes through `craft-cms` (LUT-based profiles).
//! * **Installed profiles:** the RGB and CMYK profiles in the operating system's color profile
//!   folders are listed with the others once the app names the folders ([`installed`]).
//! * The **active settings** are process-wide: the working settings (Edit → Color Settings), with
//!   the profiles [`use_document_profiles`] last put in place of the working spaces;
//!   [`crate::Color::to_rgb`] uses them. [`with_active`] puts other settings in their place on one
//!   thread, as for a document drawn through its own profiles ([`for_document`]). Code that needs
//!   deterministic numbers builds its own [`Cms`] with [`Cms::new`].

mod blues;
pub mod generic;
pub mod icc;
mod ink_table;
pub mod installed;
pub mod lab;
pub mod measured;
mod no_black;

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use generic::GenericCmyk;
pub use icc::IccProfile;
pub(crate) use ink_table::{display_inks, inks};
pub use ink_table::{with_ink_table, without_ink_table};
pub use lab::{Lab, delta_e76, delta_e2000};
pub use no_black::NoBlackTable;

use crate::Color;

pub const SRGB: &str = "sRGB IEC61966-2.1";
/// The wide-gamut RGB space with the 1998 primaries (γ 2.2, D65).
pub const WIDE_GAMUT_RGB: &str = "Wide Gamut RGB (1998 primaries)";
pub const DISPLAY_P3: &str = "Display P3";
pub const PROPHOTO_RGB: &str = "ProPhoto RGB";
/// Our parametric press model (see [`generic`]). Not an Adobe/ECI profile.
pub const GENERIC_CMYK: &str = "VectorCraft Generic CMYK (SWOP-like)";
/// VectorCraft's own press model computed from Fogra's FOGRA51 characterization data (offset on
/// premium coated paper, see [`measured`]).
pub const FOGRA51_CMYK: &str = "VectorCraft Coated CMYK (FOGRA51)";
/// VectorCraft's own press model computed from Fogra's FOGRA52 characterization data (offset on
/// wood-free uncoated paper, see [`measured`]).
pub const FOGRA52_CMYK: &str = "VectorCraft Uncoated CMYK (FOGRA52)";
/// Profile-free CMYK (`rgb = (1−c)(1−k)` …): uncalibrated, kept for legacy numbers.
pub const DEVICE_CMYK: &str = "Device CMYK (uncalibrated)";
/// The grey space greyscale exports are written in: sRGB's tone curve (a grey shows as on screen).
pub const GRAY: &str = "Gray (sRGB tone curve)";

/// Built-in RGB and CMYK working spaces, in menu order.
const BUILTIN_RGB: [&str; 4] = [SRGB, WIDE_GAMUT_RGB, DISPLAY_P3, PROPHOTO_RGB];
const BUILTIN_CMYK: [&str; 4] = [GENERIC_CMYK, FOGRA51_CMYK, FOGRA52_CMYK, DEVICE_CMYK];

/// Names earlier versions gave built-in profiles: (old name, current name). Settings, documents
/// and commands that still use an old name get the current profile.
pub const LEGACY_NAMES: &[(&str, &str)] = &[("Adobe RGB (1998) compatible", WIDE_GAMUT_RGB)]; // brand-ok: legacy alias

/// ΔE2000 above which a colour counts as out of the CMYK gamut (the gamut warning).
pub const GAMUT_THRESHOLD: f32 = 2.0;

/// ICC rendering intent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Intent {
    Perceptual,
    #[default]
    RelativeColorimetric,
    Saturation,
    AbsoluteColorimetric,
}

impl Intent {
    pub const ALL: [Intent; 4] = [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation, Intent::AbsoluteColorimetric];
    /// Parse `perceptual`, `relative`/`relativeColorimetric`, `saturation`, `absolute`/`absoluteColorimetric`.
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().replace([' ', '_', '-'], "").as_str() {
            "perceptual" => Intent::Perceptual,
            "relative" | "relativecolorimetric" => Intent::RelativeColorimetric,
            "saturation" => Intent::Saturation,
            "absolute" | "absolutecolorimetric" => Intent::AbsoluteColorimetric,
            _ => return None,
        })
    }
    pub fn id(&self) -> &'static str {
        match self {
            Intent::Perceptual => "perceptual",
            Intent::RelativeColorimetric => "relative",
            Intent::Saturation => "saturation",
            Intent::AbsoluteColorimetric => "absolute",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Intent::Perceptual => "Perceptual",
            Intent::RelativeColorimetric => "Relative Colorimetric",
            Intent::Saturation => "Saturation",
            Intent::AbsoluteColorimetric => "Absolute Colorimetric",
        }
    }
}

/// A color management policy (Edit → Color Settings): what opening a document does with a profile
/// it is tagged with that is not the working space of its model, and what embedding an image does
/// with a profile its file embeds that is not the document's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Policy {
    /// The document loses the profile; its color numbers stay as they are.
    Off,
    /// The document keeps the profile.
    #[default]
    PreserveEmbedded,
    /// The colors are converted from the profile into the working space, which keeps their
    /// appearance, and the document loses the profile.
    Convert,
    /// CMYK only: the document loses the profile; its color numbers stay as they are.
    PreserveNumbers,
}

impl Policy {
    /// The RGB policies, in menu order.
    pub const RGB: [Policy; 3] = [Policy::Off, Policy::PreserveEmbedded, Policy::Convert];
    /// The CMYK policies, in menu order.
    pub const CMYK: [Policy; 4] = [Policy::Off, Policy::PreserveEmbedded, Policy::Convert, Policy::PreserveNumbers];
    /// Parse an id of [`Policy::id`].
    pub fn parse(s: &str) -> Option<Self> {
        [Policy::Off, Policy::PreserveEmbedded, Policy::Convert, Policy::PreserveNumbers].into_iter().find(|p| p.id() == s)
    }
    pub fn id(&self) -> &'static str {
        match self {
            Policy::Off => "off",
            Policy::PreserveEmbedded => "preserveEmbedded",
            Policy::Convert => "convert",
            Policy::PreserveNumbers => "preserveNumbers",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Policy::Off => "Off",
            Policy::PreserveEmbedded => "Preserve Embedded Profiles",
            Policy::Convert => "Convert to Working Space",
            Policy::PreserveNumbers => "Preserve Numbers",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileKind {
    Rgb,
    Cmyk,
    Gray,
}

/// A profile the user can pick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileInfo {
    pub name: String,
    pub kind: ProfileKind,
    pub builtin: bool,
    /// Installed in the operating system ([`installed`]): read from its file there, not loaded.
    #[serde(default)]
    pub system: bool,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CmsError {
    #[error("unknown colour profile: {0}")]
    UnknownProfile(String),
    #[error("invalid ICC profile: {0}")]
    BadProfile(String),
    /// A sound profile whose lookup tables hold more values than a transform is built from.
    #[error("invalid ICC profile: its lookup tables are too large")]
    LargeTables,
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("cannot read profile: {0}")]
    Io(String),
}

/// Edit → Color Settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorSettings {
    /// RGB working space.
    pub rgb: String,
    /// CMYK working space.
    pub cmyk: String,
    /// Conversion intent (Convert to CMYK, document colour mode).
    pub intent: Intent,
    /// Black-point compensation.
    pub bpc: bool,
    /// The color management policy for RGB profiles (one of [`Policy::RGB`]). Settings saved
    /// without one take the default.
    #[serde(default)]
    pub rgb_policy: Policy,
    /// The color management policy for CMYK profiles. Settings saved without one take the default.
    #[serde(default)]
    pub cmyk_policy: Policy,
    /// Profile Mismatches: Ask When Opening. Off by default, as in settings saved without it.
    #[serde(default)]
    pub ask_mismatch_open: bool,
    /// Profile Mismatches: Ask When Pasting.
    #[serde(default)]
    pub ask_mismatch_paste: bool,
    /// Missing Profiles: Ask When Opening.
    #[serde(default)]
    pub ask_missing_open: bool,
}

impl Default for ColorSettings {
    fn default() -> Self {
        Self {
            rgb: SRGB.into(),
            cmyk: GENERIC_CMYK.into(),
            intent: Intent::RelativeColorimetric,
            bpc: true,
            rgb_policy: Policy::default(),
            cmyk_policy: Policy::default(),
            ask_mismatch_open: false,
            ask_mismatch_paste: false,
            ask_missing_open: false,
        }
    }
}

/// Target colour model for [`Cms::convert`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Rgb,
    Cmyk,
    Gray,
    /// CIE L*a*b* (D50).
    Lab,
}

#[derive(Clone)]
enum CmykSpace {
    Generic(Arc<GenericCmyk>),
    Device,
    Icc(Arc<IccProfile>),
}

#[derive(Clone)]
enum RgbSpace {
    Srgb,
    Icc(Arc<IccProfile>),
}

#[derive(Clone)]
enum ProofSpace {
    Rgb(String, Result<RgbSpace, CmsError>),
    Cmyk(String, Result<CmykSpace, CmsError>),
}

fn generic() -> Arc<GenericCmyk> {
    static G: OnceLock<Arc<GenericCmyk>> = OnceLock::new();
    G.get_or_init(|| Arc::new(GenericCmyk::new(generic::swop_like()))).clone()
}

/// The working space of `condition`, computed from its data once and kept.
fn measured_space(condition: &measured::Condition) -> Result<Arc<GenericCmyk>, CmsError> {
    static SPACES: [OnceLock<Option<Arc<GenericCmyk>>>; measured::CONDITIONS.len()] = [const { OnceLock::new() }; measured::CONDITIONS.len()];
    let slot = measured::CONDITIONS.iter().position(|c| c.name == condition.name).and_then(|i| SPACES.get(i));
    slot.and_then(|s| s.get_or_init(|| measured::model(condition).map(Arc::new)).clone())
        .ok_or_else(|| CmsError::BadProfile(format!("{}: the {} data does not give a press model", condition.name, condition.reference)))
}

/// The registered printing condition a built-in CMYK working space characterizes: its reference
/// name, the `/OutputConditionIdentifier` of a PDF/X output intent, and the registry it belongs
/// to (by its current or legacy name). `None` for every other profile.
pub fn characterization(name: &str) -> Option<(&'static str, &'static str)> {
    measured::condition(canonical_name(name)).map(|c| (c.reference, measured::REGISTRY))
}

static USER: RwLock<Vec<Arc<IccProfile>>> = RwLock::new(Vec::new());
// Collision identities resolve by name for document actions, but aren't global picker choices.
static DOCUMENT_ALIASES: RwLock<Vec<Weak<IccProfile>>> = RwLock::new(Vec::new());

/// Owns carried profile bytes for a document, its snapshots, or clipboard data.
#[derive(Clone)]
pub struct DocumentProfile(Arc<IccProfile>);

impl std::fmt::Debug for DocumentProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("DocumentProfile").field(&self.0.name).finish()
    }
}

fn document_profile(name: &str) -> Option<Arc<IccProfile>> {
    DOCUMENT_ALIASES.read().unwrap_or_else(|e| e.into_inner()).iter().filter_map(Weak::upgrade).find(|p| p.name == name)
}

/// Retain carried data by its registered identity, without discovering or reading files.
pub fn carried_profile(name: &str) -> Option<DocumentProfile> {
    document_profile(canonical_name(name)).map(DocumentProfile)
}

#[derive(Default)]
struct ProfileOwnerState {
    names: Vec<String>,
    owners: Vec<DocumentProfile>,
}

impl ProfileOwnerState {
    fn refresh(&mut self) {
        self.owners = self.names.iter().filter_map(|name| carried_profile(name)).collect();
    }
}

/// Runtime ownership of the carried profiles a document version or clipboard needs.
/// Each clone has its own handles, and adopts newly available data before making a snapshot.
/// Boxed, as every document holds one and few carry a profile: documents opened within each other
/// each have theirs on the stack.
#[derive(Default)]
pub struct ProfileOwners(Box<Mutex<ProfileOwnerState>>);

impl Clone for ProfileOwners {
    fn clone(&self) -> Self {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.refresh();
        Self(Box::new(Mutex::new(ProfileOwnerState { names: state.names.clone(), owners: state.owners.clone() })))
    }
}

impl std::fmt::Debug for ProfileOwners {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        f.debug_list().entries(state.owners.iter()).finish()
    }
}

// Ownership is runtime state, not document or clipboard content.
impl PartialEq for ProfileOwners {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Extend<DocumentProfile> for ProfileOwners {
    fn extend<T: IntoIterator<Item = DocumentProfile>>(&mut self, profiles: T) {
        let state = self.0.get_mut().unwrap_or_else(|e| e.into_inner());
        for profile in profiles {
            if !state.names.contains(&profile.0.name) {
                state.names.push(profile.0.name.clone());
            }
            if !state.owners.iter().any(|o| o.0.name == profile.0.name) {
                state.owners.push(profile);
            }
        }
    }
}

impl ProfileOwners {
    /// Keep only the named carried resources. The replacement owns them before old handles drop.
    pub fn retain_named<'a>(&self, names: impl IntoIterator<Item = &'a str>) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.names = names.into_iter().map(str::to_owned).collect();
        state.refresh();
    }
}
/// Counts the profiles [`register_icc`] has registered ([`profiles_generation`]).
static PROFILES_GENERATION: AtomicU64 = AtomicU64::new(0);

fn builtin_rgb_cache(name: &str) -> Option<Arc<IccProfile>> {
    static CACHE: Mutex<Vec<Arc<IccProfile>>> = Mutex::new(Vec::new());
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = c.iter().find(|p| p.name == name) {
        return Some(p.clone());
    }
    let p = Arc::new(icc::builtin_rgb(name)?);
    c.push(p.clone());
    Some(p)
}

/// A profile the user loaded, else one installed in the operating system, by name.
fn user_profile(name: &str) -> Option<Arc<IccProfile>> {
    user_profile_kind(name, None)
}

fn user_profile_kind(name: &str, kind: Option<ProfileKind>) -> Option<Arc<IccProfile>> {
    loaded_or_carried(name).or_else(|| installed::load_kind(name, kind).and_then(Result::ok))
}

fn loaded_or_carried(name: &str) -> Option<Arc<IccProfile>> {
    if let Some(retained) = retained_profile(name) {
        return Some(retained.icc);
    }
    let loaded = USER.read().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.name == name).cloned();
    loaded.or_else(|| document_profile(name))
}

/// Whether a carried profile should defer to a builtin or a profile explicitly registered by
/// the user. Other carried bytes use document identities unless they match an installed profile.
fn registered_or_builtin(name: &str) -> bool {
    let name = canonical_name(name);
    BUILTIN_RGB.contains(&name) || BUILTIN_CMYK.contains(&name) || USER.read().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p.name == name)
}

/// Whether a named device is available only while its document owners remain alive.
pub fn profile_is_document_scoped(name: &str) -> bool {
    let name = canonical_name(name);
    !registered_or_builtin(name) && document_profile(name).is_some()
}

fn document_profile_identity(key: &str) -> Option<(&str, &str)> {
    let (name, digest) = key.strip_suffix(')')?.rsplit_once(" (document ICC ")?;
    (!name.is_empty() && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())).then_some((name, digest))
}

/// The original description for a document-specific profile key.
pub fn document_profile_name(key: &str) -> Option<&str> {
    document_profile_identity(key).map(|(name, _)| name)
}

/// Resolve a profile now, including its file and usable transforms, before committing a setting.
pub fn validate_profile(name: &str, kind: ProfileKind) -> Result<(), CmsError> {
    validate_profiles(&[(name, kind)])
}

/// Validate every requested space before pinning any installed bytes.
pub fn validate_profiles(profiles: &[(&str, ProfileKind)]) -> Result<(), CmsError> {
    validate_profiles_using(profiles, true)
}

/// Check a device without pinning its file, for settings that only serialize its name.
pub fn check_profile(name: &str, kind: ProfileKind) -> Result<(), CmsError> {
    validate_profiles_using(&[(name, kind)], false)
}

fn validate_profiles_using(profiles: &[(&str, ProfileKind)], pin: bool) -> Result<(), CmsError> {
    let mut installed_profiles = Vec::new();
    for &(name, kind) in profiles {
        let name = canonical_name(name);
        match kind {
            ProfileKind::Gray => return Err(CmsError::Unsupported("grayscale profiles can't be working spaces yet".into())),
            ProfileKind::Rgb if BUILTIN_RGB.contains(&name) => continue,
            ProfileKind::Cmyk if BUILTIN_CMYK.contains(&name) => continue,
            _ => {}
        }
        if let Some(profile) = loaded_or_carried(name) {
            if profile.kind != kind {
                return Err(installed::wrong_kind(name, kind));
            }
            continue;
        }
        installed_profiles.push((name, kind));
    }
    if installed_profiles.is_empty() {
        return Ok(());
    }
    loop {
        let requested = || installed_profiles.iter().map(|&(name, kind)| (name, Some(kind)));
        installed::refresh_for(requested());
        let revision = installed::catalog_revision();
        let candidates = installed_profiles
            .iter()
            .map(|&(name, kind)| {
                installed::candidate_in_listing(name, kind).ok_or_else(|| CmsError::UnknownProfile(name.into()))?.map_err(|error| match error {
                    CmsError::Unsupported(_) => error,
                    _ => CmsError::UnknownProfile(name.into()),
                })
            })
            .collect::<Result<Vec<_>, CmsError>>();
        if candidates.is_err() {
            installed::refresh_for(requested());
        }
        if installed::catalog_revision() != revision {
            continue;
        }
        let candidates = candidates?;
        if !pin || installed::try_commit(&candidates) {
            return Ok(());
        }
    }
}

/// The profile catalog changed: conversions through a profile looked up by name are made again.
fn installed_changed() {
    PROFILES_GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn cmyk_space(name: &str) -> Result<CmykSpace, CmsError> {
    let canonical = canonical_name(name);
    if let Some(c) = measured::condition(canonical) {
        return measured_space(c).map(CmykSpace::Generic);
    }
    match canonical {
        GENERIC_CMYK => Ok(CmykSpace::Generic(generic())),
        DEVICE_CMYK => Ok(CmykSpace::Device),
        _ => match user_profile_kind(name, Some(ProfileKind::Cmyk)) {
            Some(p) if p.kind == ProfileKind::Cmyk => Ok(CmykSpace::Icc(p)),
            Some(_) => Err(CmsError::Unsupported(format!("{name} is not a CMYK profile"))),
            None => Err(CmsError::UnknownProfile(name.into())),
        },
    }
}

fn rgb_space(name: &str) -> Result<RgbSpace, CmsError> {
    if name == SRGB {
        return Ok(RgbSpace::Srgb);
    }
    if let Some(p) = builtin_rgb_cache(name) {
        return Ok(RgbSpace::Icc(p));
    }
    match user_profile_kind(name, Some(ProfileKind::Rgb)) {
        Some(p) if p.kind == ProfileKind::Rgb => Ok(RgbSpace::Icc(p)),
        Some(_) => Err(CmsError::Unsupported(format!("{name} is not an RGB profile"))),
        None => Err(CmsError::UnknownProfile(name.into())),
    }
}

/// The current name of a profile: names earlier versions used resolve to today's name.
pub fn canonical_name(name: &str) -> &str {
    LEGACY_NAMES.iter().find(|(old, _)| *old == name).map_or(name, |(_, new)| new)
}

/// An available profile by its current or legacy name.
pub fn profile(name: &str) -> Option<ProfileInfo> {
    let name = canonical_name(name);
    if let Some(retained) = retained_profile(name) {
        return Some(retained.info);
    }
    profiles()
        .into_iter()
        .find(|p| p.name == name)
        .or_else(|| document_profile(name).map(|p| ProfileInfo { name: p.name.clone(), kind: p.kind, builtin: false, system: false }))
        .or_else(|| installed::pinned_kind(name).map(|kind| ProfileInfo { name: name.into(), kind, builtin: false, system: true }))
}

/// A profile as it was when it was resolved, for work that looks it up by name after the profile
/// may have been removed or replaced.
#[derive(Clone)]
pub struct RetainedProfile {
    info: ProfileInfo,
    icc: Arc<IccProfile>,
}

thread_local! {
    /// The profiles [`RetainedProfile::with_lookups`] put in front of the others on this thread.
    static RETAINED_PROFILES: RefCell<Vec<RetainedProfile>> = const { RefCell::new(Vec::new()) };
}

fn retained_profile(name: &str) -> Option<RetainedProfile> {
    RETAINED_PROFILES.with(|kept| kept.borrow().iter().find(|p| p.info.name == name).cloned())
}

impl RetainedProfile {
    /// Keep the RGB or CMYK profile `name`. `None` for a built-in profile, which needs no copy, and
    /// when there is no such profile or its file can't be read.
    pub fn resolve(name: &str) -> Option<Self> {
        let canonical = canonical_name(name);
        if BUILTIN_RGB.contains(&canonical) || BUILTIN_CMYK.contains(&canonical) {
            return None;
        }
        let info = profile(canonical).filter(|p| p.kind != ProfileKind::Gray)?;
        let icc = user_profile_kind(&info.name, Some(info.kind)).filter(|p| p.kind == info.kind)?;
        Some(Self { info, icc })
    }

    /// Run `f` with `profiles` found by their names on this thread, whatever profiles the app has by then.
    pub fn with_lookups<R>(profiles: Vec<Self>, f: impl FnOnce() -> R) -> R {
        /// Puts back the profiles this thread had before, when `f` returns or unwinds.
        struct Restore(Vec<RetainedProfile>);
        impl Drop for Restore {
            fn drop(&mut self) {
                RETAINED_PROFILES.with(|kept| *kept.borrow_mut() = std::mem::take(&mut self.0));
            }
        }
        let _restore = Restore(RETAINED_PROFILES.with(|kept| kept.replace(profiles)));
        f()
    }
}

/// Every picker profile: built-in first, then explicitly loaded profiles,
/// then installed profiles ([`installed::list`]) except names already offered.
pub fn profiles() -> Vec<ProfileInfo> {
    let mut v: Vec<ProfileInfo> = BUILTIN_RGB
        .iter()
        .map(|n| ProfileInfo { name: (*n).into(), kind: ProfileKind::Rgb, builtin: true, system: false })
        .chain(BUILTIN_CMYK.iter().map(|n| ProfileInfo { name: (*n).into(), kind: ProfileKind::Cmyk, builtin: true, system: false }))
        .collect();
    for p in USER.read().unwrap_or_else(|e| e.into_inner()).iter() {
        v.push(ProfileInfo { name: p.name.clone(), kind: p.kind, builtin: false, system: false });
    }
    let loaded = v.len();
    for p in installed::list().iter() {
        if !v[..loaded].iter().any(|x| x.name == p.name) {
            v.push(ProfileInfo { name: p.name.clone(), kind: p.kind, builtin: false, system: true });
        }
    }
    v
}

/// Register an ICC profile from bytes (named by its description unless `name` is given).
/// Re-registering a name replaces the old profile.
pub fn register_icc(bytes: &[u8], name: Option<String>) -> Result<ProfileInfo, CmsError> {
    register_parsed_icc(IccProfile::from_bytes(name, bytes)?, None)
}

/// Register the profile by its description, checking the color space if it replaces a working profile.
pub fn register_icc_for_working_spaces(bytes: &[u8], working: &ColorSettings) -> Result<ProfileInfo, CmsError> {
    register_parsed_icc(IccProfile::from_bytes(None, bytes)?, Some(working))
}

fn register_parsed_icc(p: IccProfile, working: Option<&ColorSettings>) -> Result<ProfileInfo, CmsError> {
    if p.kind == ProfileKind::Gray {
        return Err(CmsError::Unsupported("grayscale profiles can't be working spaces yet".into()));
    }
    let builtin = canonical_name(&p.name);
    if BUILTIN_RGB.contains(&builtin) || BUILTIN_CMYK.contains(&builtin) {
        return Err(CmsError::Unsupported(format!("{} clashes with a built-in profile name", p.name)));
    }
    if !p.usable() {
        return Err(CmsError::Unsupported(format!("{}: no usable transform to/from sRGB", p.name)));
    }
    if document_profile_name(&p.name).is_some() {
        return Err(CmsError::Unsupported("the profile name is reserved for document color profiles".into()));
    }
    if let Some(working) = working {
        if p.name == working.rgb && p.kind != ProfileKind::Rgb {
            return Err(CmsError::Unsupported(format!("{} is not an RGB profile", p.name)));
        }
        if p.name == working.cmyk && p.kind != ProfileKind::Cmyk {
            return Err(CmsError::Unsupported(format!("{} is not a CMYK profile", p.name)));
        }
    }
    let info = ProfileInfo { name: p.name.clone(), kind: p.kind, builtin: false, system: false };
    let mut u = USER.write().unwrap_or_else(|e| e.into_inner());
    u.retain(|x| x.name != info.name);
    u.push(Arc::new(p));
    drop(u);
    clear_proof_cache();
    PROFILES_GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(info)
}

/// The SHA-256 of `bytes` as 64 lower-case hexadecimal digits.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut digits = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        let _ = write!(digits, "{b:02x}");
    }
    digits
}

/// Register a native document's carried bytes without shadowing an installed profile.
/// Built-ins and explicitly registered names retain precedence. Carried bytes use a deterministic
/// document identity so later OS installations cannot collide with their names.
/// Keep the returned owner with the document and any snapshots or transfers that need its profile.
pub fn register_document_icc(bytes: &[u8], name: &str) -> Result<(ProfileInfo, Option<DocumentProfile>), CmsError> {
    if registered_or_builtin(name) {
        return profile(name).map(|info| (info, None)).ok_or_else(|| CmsError::UnknownProfile(name.into()));
    }
    let digest = sha256_hex(bytes);
    let saved = document_profile_identity(name);
    if let Some((label, recorded)) = saved
        && recorded != digest
    {
        return Err(CmsError::BadProfile(format!("{label}: the embedded bytes differ from the document profile's identity")));
    }
    // The strong reference covers both the comparison and the returned registration.
    if let Some(existing) = document_profile(name)
        && existing.bytes()? == bytes
    {
        return Ok(owned_document_profile(existing));
    }
    let mut p = IccProfile::from_bytes(Some(name.into()), bytes)?;
    if p.kind == ProfileKind::Gray || !p.usable() {
        return Err(CmsError::Unsupported(format!("{name}: no usable RGB or CMYK transform to/from sRGB")));
    }
    let mut aliases = loop {
        let system = installed::candidate(name).and_then(Result::ok);
        let mut aliases = DOCUMENT_ALIASES.write().unwrap_or_else(|e| e.into_inner());
        aliases.retain(|p| p.strong_count() > 0);
        // Another opening may have registered the name while these bytes were parsed.
        let existing = aliases.iter().filter_map(Weak::upgrade).find(|p| p.name == name);
        if let Some(existing) = existing.as_ref()
            && existing.bytes()? == bytes
        {
            return Ok(owned_document_profile(existing.clone()));
        }
        let system_name = installed::contains_name(name);
        if existing.is_none()
            && system_name
            && let Some(system) = system.as_ref().filter(|p| p.profile.bytes().is_ok_and(|installed| installed == bytes))
        {
            if installed::try_commit(std::slice::from_ref(system)) {
                return Ok((ProfileInfo { name: system.profile.name.clone(), kind: system.profile.kind, builtin: false, system: true }, None));
            }
            // Recheck the installed bytes after a catalog change before creating a document identity.
            continue;
        }
        break aliases;
    };
    p.name = if saved.is_some() { name.into() } else { format!("{name} (document ICC {digest})") };
    if let Some(existing) = aliases.iter().filter_map(Weak::upgrade).find(|existing| existing.name == p.name) {
        if existing.bytes()? != bytes {
            return Err(CmsError::BadProfile("the embedded profile key already names different bytes".into()));
        }
        return Ok(owned_document_profile(existing));
    }
    let p = Arc::new(p.with_document_lifetime());
    aliases.push(Arc::downgrade(&p));
    drop(aliases);
    clear_proof_cache();
    PROFILES_GENERATION.fetch_add(1, Ordering::Relaxed);
    Ok(owned_document_profile(p))
}

fn owned_document_profile(p: Arc<IccProfile>) -> (ProfileInfo, Option<DocumentProfile>) {
    let info = ProfileInfo { name: p.name.clone(), kind: p.kind, builtin: false, system: false };
    (info, Some(DocumentProfile(p)))
}

/// Forget a profile [`register_icc`] registered (by its name); `false` when there is none of that
/// name. Built-in and carried profiles belong to their owners and cannot be removed here.
/// Callers check [`active_settings`] first and refresh settings that used the removed profile.
pub fn unregister_icc(name: &str) -> bool {
    let mut u = USER.write().unwrap_or_else(|e| e.into_inner());
    let before = u.len();
    u.retain(|x| x.name != name);
    let removed = u.len() != before;
    drop(u);
    // Carried registrations belong to their owners, not the explicitly loaded profile store.
    DOCUMENT_ALIASES.write().unwrap_or_else(|e| e.into_inner()).retain(|p| p.strong_count() > 0);
    if removed {
        clear_proof_cache();
        PROFILES_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    removed
}

/// Changes when a named profile is registered, removed, or finally released, and when the
/// installed catalog changes or is explicitly rescanned. Conversions through a profile looked
/// up by name, such as a [`ProofTarget::Cmyk`] proof, give the same colors while it stays the same.
pub fn profiles_generation() -> u64 {
    PROFILES_GENERATION.load(Ordering::Relaxed)
}

/// Whether ICC files `a` and `b` are one CMYK profile: the same bytes, or both the profile of one
/// built-in press, which versions of the app pack differently. Inks need no conversion between them.
pub fn same_cmyk_profile(a: &[u8], b: &[u8]) -> bool {
    let press = |bytes| IccProfile::from_bytes(None, bytes).ok()?.builtin_cmyk();
    a == b || press(a).is_some_and(|name| press(b) == Some(name))
}

/// Profile `name` as an ICC file to embed in an export: any RGB or CMYK profile of [`profiles`]
/// (by its current or legacy name), or [`GRAY`]. Built-in profiles are written in code from the
/// CMS: the RGB spaces from their primaries, the CMYK spaces as lookup tables sampled from their
/// model (both directions, perceptual and relative colorimetric, Lab PCS, with the model's paper
/// as the media white point; the colorimetric Lab → CMYK table without black-point
/// compensation, the perceptual and saturation ones with it); a profile the user
/// loaded, or one installed in the operating system, is the file it came from. Cached.
pub fn icc_bytes(name: &str) -> Result<Arc<[u8]>, CmsError> {
    let name = canonical_name(name);
    if let Some(p) = user_profile(name) {
        return p.bytes().map(Arc::from);
    }
    builtin_icc_bytes(name)
}

/// Generated bytes without consulting the loaded or installed profile catalogs.
fn builtin_icc_bytes(name: &str) -> Result<Arc<[u8]>, CmsError> {
    static CACHE: Mutex<Vec<(String, Arc<[u8]>)>> = Mutex::new(Vec::new());
    if let Some((_, b)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(n, _)| n == name) {
        return Ok(b.clone());
    }
    let bytes: Arc<[u8]> = if name == GRAY {
        icc::encode(&icc::gray_profile(name))
    } else if BUILTIN_CMYK.contains(&name) {
        // The perceptual and saturation tables map the shadows with black-point compensation; the
        // colorimetric table is the inverse of the CMYK → Lab table, without it.
        let mapped = Cms::new(&ColorSettings { cmyk: name.into(), bpc: true, ..ColorSettings::default() })?;
        let cms = Cms::new(&ColorSettings { cmyk: name.into(), bpc: false, ..ColorSettings::default() })?;
        let paper = match &cms.cmyk {
            CmykSpace::Generic(g) => g.paper_xyz(),
            CmykSpace::Device | CmykSpace::Icc(_) => lab::D50,
        };
        let copyright = match measured::condition(name) {
            Some(c) => format!("Computed by VectorCraft from the {} characterization data. Data source: Fogra, www.fogra.org", c.reference),
            None => icc::NO_COPYRIGHT.to_string(),
        };
        let to_lab = |c| cms.cmyk_to_lab(c);
        let shadows = |l| mapped.lab_to_cmyk(l, Intent::RelativeColorimetric);
        icc::encode(&icc::cmyk_profile(name, paper, &copyright, to_lab, shadows, |l| cms.lab_to_cmyk(l, Intent::RelativeColorimetric))?)
    } else {
        icc::builtin_rgb_bytes(name)?
    }
    .into();
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).push((name.to_string(), bytes.clone()));
    Ok(bytes)
}

/// Load a `.icc`/`.icm` file from disk (native only).
#[cfg(not(target_arch = "wasm32"))]
pub fn load_icc_file(path: &std::path::Path) -> Result<ProfileInfo, CmsError> {
    let bytes = std::fs::read(path).map_err(|e| CmsError::Io(format!("{}: {e}", path.display())))?;
    register_icc(&bytes, None)
}

/// A colour-management context: resolved working spaces plus conversion settings.
#[derive(Clone)]
pub struct Cms {
    settings: ColorSettings,
    rgb: RgbSpace,
    cmyk: CmykSpace,
    /// The working settings, when a document's assigned profiles take the place of their spaces
    /// ([`use_document_profiles`]): a [`ProofTarget::WorkingCmyk`] proof simulates their CMYK space.
    working: Option<Arc<Cms>>,
    /// The settings that colors separate with when this CMYK space only shows inks
    /// ([`Self::for_recoloring_inks`]).
    separation: Option<Arc<Cms>>,
    generation: u64,
    proof_space: Option<ProofSpace>,
}

impl std::fmt::Debug for Cms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cms").field("settings", &self.settings).finish()
    }
}

impl Default for Cms {
    fn default() -> Self {
        Self {
            settings: ColorSettings::default(),
            rgb: RgbSpace::Srgb,
            cmyk: CmykSpace::Generic(generic()),
            working: None,
            separation: None,
            generation: profiles_generation(),
            proof_space: None,
        }
    }
}

impl Cms {
    /// An opaque identity for the resolved source profile, independent of its displayed name.
    pub fn source_profile_identity(&self, kind: ProfileKind) -> Option<String> {
        Some(match kind {
            ProfileKind::Rgb => match &self.rgb {
                RgbSpace::Srgb => format!("builtin:{SRGB}"),
                RgbSpace::Icc(profile) => profile.identity().to_owned(),
            },
            ProfileKind::Cmyk => match &self.cmyk {
                CmykSpace::Device => format!("builtin:{DEVICE_CMYK}"),
                CmykSpace::Generic(_) => format!("builtin:{}", self.settings.cmyk),
                CmykSpace::Icc(profile) => profile.identity().to_owned(),
            },
            ProfileKind::Gray => return None,
        })
    }

    /// Whether two contexts retain the same source profile for one color model.
    pub fn same_source_profile(&self, other: &Self, kind: ProfileKind) -> bool {
        let same = |a: &Arc<IccProfile>, b: &Arc<IccProfile>| Arc::ptr_eq(a, b) || a.identity() == b.identity();
        match kind {
            ProfileKind::Rgb => match (&self.rgb, &other.rgb) {
                (RgbSpace::Srgb, RgbSpace::Srgb) => true,
                (RgbSpace::Icc(a), RgbSpace::Icc(b)) => same(a, b),
                _ => false,
            },
            ProfileKind::Cmyk => match (&self.cmyk, &other.cmyk) {
                (CmykSpace::Icc(a), CmykSpace::Icc(b)) => same(a, b),
                (CmykSpace::Device, CmykSpace::Device) => true,
                (CmykSpace::Generic(_), CmykSpace::Generic(_)) => self.settings.cmyk == other.settings.cmyk,
                _ => false,
            },
            ProfileKind::Gray => false,
        }
    }

    /// Whether [`Self::cmyk_to_srgb`] gives the same colors here as in `other`, the paper color left
    /// out: the CMYK space and, where that space uses it, the black-point compensation are the same.
    pub fn shows_inks_as(&self, other: &Self) -> bool {
        self.same_source_profile(other, ProfileKind::Cmyk) && (self.settings.bpc == other.settings.bpc || matches!(self.cmyk, CmykSpace::Device))
    }

    /// Use retained source profiles with this context's current conversion options.
    pub fn with_source_profiles(&self, source: &Self) -> Self {
        let mut context = self.clone();
        context.rgb = source.rgb.clone();
        context.cmyk = source.cmyk.clone();
        context.settings.rgb = source.settings.rgb.clone();
        context.settings.cmyk = source.settings.cmyk.clone();
        context.proof_space = None;
        context
    }

    /// Bytes of the CMYK profile this context actually uses, for tagging its output.
    pub fn cmyk_icc_bytes(&self) -> Result<Arc<[u8]>, CmsError> {
        match &self.cmyk {
            CmykSpace::Icc(profile) => profile.bytes().map(Arc::from),
            CmykSpace::Device | CmykSpace::Generic(_) => icc_bytes(&self.settings.cmyk),
        }
    }

    /// A strict, pinned source for one color model, retaining this context's other space and
    /// settings. Unlike `for_document`, failure never substitutes a working source profile.
    pub fn with_source_profile(&self, name: &str, kind: ProfileKind) -> Result<Self, CmsError> {
        let mut source = self.clone();
        let name = canonical_name(name);
        match kind {
            ProfileKind::Rgb => {
                source.rgb = rgb_space(name)?;
                source.settings.rgb = name.into();
            }
            ProfileKind::Cmyk => {
                source.cmyk = cmyk_space(name)?;
                source.settings.cmyk = name.into();
            }
            ProfileKind::Gray => return Err(CmsError::Unsupported("grayscale source profiles aren't supported".into())),
        }
        source.proof_space = None;
        Ok(source)
    }

    /// Profiles named by a legacy name are stored under their current name.
    pub fn new(settings: &ColorSettings) -> Result<Self, CmsError> {
        let settings = ColorSettings { rgb: canonical_name(&settings.rgb).into(), cmyk: canonical_name(&settings.cmyk).into(), ..settings.clone() };
        validate_profiles(&[(&settings.rgb, ProfileKind::Rgb), (&settings.cmyk, ProfileKind::Cmyk)])?;
        loop {
            let generation = profiles_generation();
            let spaces = rgb_space(&settings.rgb).and_then(|rgb| cmyk_space(&settings.cmyk).map(|cmyk| (rgb, cmyk)));
            if generation != profiles_generation() {
                continue;
            }
            let (rgb, cmyk) = spaces?;
            return Ok(Self { rgb, cmyk, settings, working: None, separation: None, generation, proof_space: None });
        }
    }
    /// These settings with the ICC profile `bytes` as the CMYK space, for CMYK colors that carry a
    /// profile of their own (a CMYK image's embedded profile). The profile is not registered: it
    /// is not listed in [`profiles`] and no setting can name it. An error for a profile that does
    /// not parse, is not a CMYK profile, or has no usable transform to sRGB. A profile that has none
    /// from sRGB is taken, though [`register_icc`] refuses it: its inks show in their colors, and no
    /// other color separates into them ([`Self::can_separate`]).
    pub fn with_cmyk_icc(&self, bytes: &[u8]) -> Result<Self, CmsError> {
        self.with_cmyk_profile(Arc::new(IccProfile::from_bytes(None, bytes)?))
    }

    /// These settings for recoloring inks that carry the CMYK profile `bytes`. The inks show in it, and
    /// colors separate into it with the intent of [`Self::separating_intent`]. When that gives none,
    /// colors separate as they do with these settings. An error as [`Self::with_cmyk_icc`] gives.
    pub fn for_recoloring_inks(self: &Arc<Self>, bytes: &[u8]) -> Result<Arc<Self>, CmsError> {
        let mut own = self.with_cmyk_icc(bytes)?;
        match own.separating_intent(self.settings.intent) {
            Some(intent) => own.settings.intent = intent,
            None => own.separation = Some(Arc::clone(self)),
        }
        Ok(Arc::new(own))
    }

    /// [`Self::with_cmyk_icc`] for a profile that has been read, which these settings share.
    pub fn with_cmyk_profile(&self, p: Arc<IccProfile>) -> Result<Self, CmsError> {
        if p.kind != ProfileKind::Cmyk {
            return Err(CmsError::Unsupported(format!("{} is not a CMYK profile", p.name)));
        }
        if !p.converts_to_srgb() {
            return Err(CmsError::Unsupported(format!("{}: no usable transform to/from sRGB", p.name)));
        }
        Ok(Self { cmyk: CmykSpace::Icc(p), separation: None, ..self.clone() })
    }

    /// [`IccProfile::missing_output_tables`] of the CMYK space. Empty for a built-in space.
    pub fn missing_cmyk_tables(&self) -> Vec<&'static str> {
        match &self.cmyk {
            CmykSpace::Icc(profile) => profile.missing_output_tables(),
            CmykSpace::Generic(_) | CmykSpace::Device => vec![],
        }
    }
    pub fn settings(&self) -> &ColorSettings {
        &self.settings
    }

    /// Identities of the resolved RGB and CMYK ICC profiles; a space without an ICC profile has no id.
    /// A context retains these identities when a registry name is replaced, so caches distinguish
    /// retained contexts from new ones with the same settings.
    pub fn resolved_profile_ids(&self) -> (Option<u64>, Option<u64>) {
        let rgb = match &self.rgb {
            RgbSpace::Srgb => None,
            RgbSpace::Icc(p) => Some(p.cache_id()),
        };
        let cmyk = match &self.cmyk {
            CmykSpace::Icc(p) => Some(p.cache_id()),
            CmykSpace::Generic(_) | CmykSpace::Device => None,
        };
        (rgb, cmyk)
    }
    pub fn rgb_is_srgb(&self) -> bool {
        matches!(self.rgb, RgbSpace::Srgb)
    }

    /// Whether the working CMYK space uses the uncalibrated Device CMYK formula.
    pub fn cmyk_is_device(&self) -> bool {
        matches!(self.cmyk, CmykSpace::Device)
    }

    /// Whether RGB numbers in `profile` already use the ICC profile held by this context. A built-in
    /// space also matches the file [`icc_bytes`] writes for it, whose name and copyright tags the
    /// profile held here doesn't have.
    pub fn uses_rgb_icc(&self, profile: &IccProfile) -> bool {
        matches!(&self.rgb, RgbSpace::Icc(own) if own.identity() == profile.identity() || profile.is_file_of_builtin(&own.name))
    }

    /// Convert tagged device values to the destination RGB space with its conversion options. RGB
    /// numbers already in that space stay as they are.
    pub fn tagged_to_rgb(&self, source: &IccProfile, values: &[f32]) -> Option<[f32; 3]> {
        if self.uses_rgb_icc(source) || (self.rgb_is_srgb() && source.is_file_of_builtin(SRGB)) {
            return values.try_into().ok();
        }
        let destination = match &self.rgb {
            RgbSpace::Srgb => builtin_rgb_cache(SRGB)?,
            RgbSpace::Icc(profile) => Arc::clone(profile),
        };
        source.to_rgb_of(&destination, values, self.settings.intent, self.settings.bpc)
    }

    /// Convert a run of pixels tagged with `source` to the destination RGB space with its
    /// conversion options, in one pass of the cached transforms: the profile's channels a pixel in
    /// `values`, three values a pixel in `out`. A `source` that is the destination's own profile
    /// converts like any other ([`Self::uses_rgb_icc`] tells). `None` when the slices don't hold
    /// the same number of whole pixels or no transform can be built.
    pub fn tagged_to_rgb_pixels(&self, source: &IccProfile, values: &[f32], out: &mut [f32]) -> Option<()> {
        let destination = match &self.rgb {
            RgbSpace::Srgb => builtin_rgb_cache(SRGB)?,
            RgbSpace::Icc(profile) => Arc::clone(profile),
        };
        source.to_rgb_pixels_of(&destination, values, out, self.settings.intent, self.settings.bpc)
    }

    /// Bytes of the RGB profile this context actually uses, for tagging its output.
    pub fn rgb_icc_bytes(&self) -> Result<Arc<[u8]>, CmsError> {
        match &self.rgb {
            RgbSpace::Icc(profile) if !BUILTIN_RGB.contains(&profile.name.as_str()) => profile.bytes().map(Arc::from),
            RgbSpace::Srgb | RgbSpace::Icc(_) => icc_bytes(&self.settings.rgb),
        }
    }

    /// Convert inks from a carried CMYK profile into this context's CMYK space with its conversion
    /// options. Inks already in that space stay as they are. `None` when the profile has no
    /// transform for the rendering intent.
    pub fn tagged_cmyk(&self, profile: &Arc<IccProfile>, values: [f32; 4]) -> Option<Color> {
        self.tagged_cmyk_with_status(profile, values).map(|(color, _)| color)
    }

    /// [`Self::tagged_cmyk`], and whether the conversion went without the black-point compensation
    /// asked for because a profile's black point can't be measured.
    pub fn tagged_cmyk_with_status(&self, profile: &Arc<IccProfile>, values: [f32; 4]) -> Option<(Color, bool)> {
        let matches_destination = match &self.cmyk {
            CmykSpace::Icc(own) => {
                Arc::ptr_eq(own, profile)
                    || own.identity() == profile.identity()
                    || own.builtin_cmyk().is_some_and(|name| profile.is_builtin_cmyk(name))
            }
            CmykSpace::Device | CmykSpace::Generic(_) => profile.is_builtin_cmyk(&self.settings.cmyk),
        };
        if matches_destination {
            let [c, m, y, k] = values;
            return Some((Color::cmyk(c, m, y, k), false));
        }
        let (intent, bpc) = (self.settings.intent, self.settings.bpc);
        let inks = values.map(|v| v.clamp(0.0, 1.0));
        // A built-in press separates the profile's own Lab, so inks outside sRGB keep their color.
        let ([c, m, y, k], bpc_skipped) = match &self.cmyk {
            CmykSpace::Generic(press) => {
                profile.to_d50_lab(&inks, intent, bpc).map(|(lab, skipped)| (press.from_lab(lab, intent, bpc && !skipped), skipped))
            }
            // A profile without an inverse has no measurable black: it converts uncompensated.
            CmykSpace::Device => {
                let srgb = builtin_rgb_cache(SRGB)?;
                let uncompensated = || profile.to_rgb_of(&srgb, &inks, intent, false).map(|rgb| (rgb, bpc));
                let made = profile.to_rgb_of_with_status(&srgb, &inks, intent, bpc).or_else(uncompensated);
                made.map(|(rgb, skipped)| (naive_rgb_to_cmyk(rgb), skipped))
            }
            CmykSpace::Icc(dest) => profile.to_cmyk_of_with_status(dest, &inks, intent, bpc),
        }?;
        Some((Color::cmyk(c, m, y, k), bpc_skipped))
    }

    /// Convert untagged sRGB values to the destination RGB space as the same values tagged sRGB
    /// convert ([`Self::tagged_to_rgb`]).
    pub fn assumed_srgb_to_rgb(&self, srgb: [f32; 3]) -> Option<[f32; 3]> {
        self.tagged_to_rgb(builtin_rgb_cache(SRGB)?.as_ref(), &srgb)
    }

    /// RGB pixels `v` (0..1, three values each) in the profile `source`, or in sRGB without one,
    /// converted to this context's RGB space in `dst`, with the relative colorimetric intent images
    /// are shown with and not through sRGB. `None` when `source` isn't RGB, `v` doesn't hold whole
    /// pixels, `dst` is of another length or no transform can be built.
    pub fn rgb_pixels_to_rgb(&self, source: Option<&IccProfile>, v: &[f32], dst: &mut [f32]) -> Option<()> {
        let srgb = builtin_rgb_cache(SRGB)?;
        let source = source.unwrap_or(&srgb);
        let dest = match &self.rgb {
            RgbSpace::Srgb => &srgb,
            RgbSpace::Icc(profile) => profile,
        };
        (source.kind == ProfileKind::Rgb).then(|| source.to_rgb_pixels_of(dest, v, dst, Intent::RelativeColorimetric, false))?
    }

    /// Pin a named proof device once for a table or render operation, including a failed
    /// resolution. Source and working spaces keep this context's snapshot semantics.
    pub fn resolved_proof(&self, proof: &ProofSetup) -> Self {
        let mut c = self.clone();
        c.proof_space = match &proof.target {
            ProofTarget::Rgb(name) => Some(ProofSpace::Rgb(name.clone(), self.proof_rgb_space(name))),
            ProofTarget::Cmyk(name) => Some(ProofSpace::Cmyk(name.clone(), self.proof_cmyk_space(name))),
            _ => None,
        };
        c
    }

    fn proof_rgb_space(&self, name: &str) -> Result<RgbSpace, CmsError> {
        if let Some(ProofSpace::Rgb(n, space)) = &self.proof_space
            && n == name
        {
            return space.clone();
        }
        rgb_space(canonical_name(name))
    }

    fn proof_cmyk_space(&self, name: &str) -> Result<CmykSpace, CmsError> {
        if let Some(ProofSpace::Cmyk(n, space)) = &self.proof_space
            && n == name
        {
            return space.clone();
        }
        cmyk_space(name)
    }

    /// Working RGB → display sRGB.
    pub fn rgb_to_srgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        match &self.rgb {
            RgbSpace::Srgb => rgb,
            RgbSpace::Icc(p) => p.to_srgb(&rgb, Intent::RelativeColorimetric).unwrap_or(rgb),
        }
    }
    /// Display sRGB → working RGB.
    pub fn srgb_to_rgb(&self, srgb: [f32; 3]) -> [f32; 3] {
        match &self.rgb {
            RgbSpace::Srgb => srgb,
            RgbSpace::Icc(p) => p.from_srgb(srgb, Intent::RelativeColorimetric).map(|v| [v[0], v[1], v[2]]).unwrap_or(srgb),
        }
    }

    fn cmyk_to_srgb_in(space: &CmykSpace, cmyk: [f32; 4], absolute: bool, bpc: bool) -> [f32; 3] {
        let cmyk = cmyk.map(|v| v.clamp(0.0, 1.0));
        match space {
            CmykSpace::Generic(g) => g.to_srgb(cmyk, absolute, bpc),
            CmykSpace::Device => naive_cmyk_to_rgb(cmyk),
            CmykSpace::Icc(p) => {
                // With black-point compensation the profile's black maps onto sRGB black, as
                // `cmyk_to_srgb` shows the working space.
                if bpc
                    && !absolute
                    && let Some(srgb) = builtin_rgb_cache(SRGB)
                    && let Some(v) = p.to_rgb_of(&srgb, &cmyk, Intent::RelativeColorimetric, true)
                {
                    return v;
                }
                let i = if absolute { Intent::AbsoluteColorimetric } else { Intent::RelativeColorimetric };
                p.to_srgb(&cmyk, i).unwrap_or_else(|| naive_cmyk_to_rgb(cmyk))
            }
        }
    }

    fn srgb_to_cmyk_in(space: &CmykSpace, srgb: [f32; 3], intent: Intent, bpc: bool) -> [f32; 4] {
        match space {
            CmykSpace::Generic(g) => g.from_srgb(srgb, intent, bpc),
            CmykSpace::Device => naive_rgb_to_cmyk(srgb),
            CmykSpace::Icc(p) => p.from_srgb_with_bpc(srgb, intent, bpc).map(|v| [v[0], v[1], v[2], v[3]]).unwrap_or_else(|| naive_rgb_to_cmyk(srgb)),
        }
    }

    /// CMYK in the working space → display sRGB (`absolute` simulates the paper colour). An ICC
    /// CMYK profile converts as [`Self::cmyk_to_rgb`] does into sRGB (with the settings'
    /// black-point compensation), so what shows is what an RGB export writes.
    pub fn cmyk_to_srgb(&self, cmyk: [f32; 4], absolute: bool) -> [f32; 3] {
        if let (false, CmykSpace::Icc(p)) = (absolute, &self.cmyk)
            && let Some(srgb) = builtin_rgb_cache(SRGB)
            && let Some(v) = p.to_rgb_of(&srgb, &cmyk.map(|v| v.clamp(0.0, 1.0)), Intent::RelativeColorimetric, self.settings.bpc)
        {
            return v;
        }
        Self::cmyk_to_srgb_in(&self.cmyk, cmyk, absolute, self.settings.bpc)
    }
    /// CMYK in the working space → working RGB with `intent`. An ICC CMYK profile converts
    /// directly into the RGB profile: not through display sRGB, which would clip colours a wider
    /// RGB space holds (Wide Gamut RGB keeps CMYK cyan that sRGB can't show), and with the
    /// settings' black-point compensation. The built-in CMYK spaces go through sRGB as before
    /// (Generic CMYK compensates in its own model); with the absolute colorimetric intent the
    /// paper colour shows.
    pub fn cmyk_to_rgb(&self, cmyk: [f32; 4], intent: Intent) -> [f32; 3] {
        let cmyk = cmyk.map(|v| v.clamp(0.0, 1.0));
        let src = match &self.cmyk {
            CmykSpace::Icc(p) => Some(p.clone()),
            CmykSpace::Generic(_) | CmykSpace::Device => None,
        };
        let dest = match &self.rgb {
            RgbSpace::Icc(p) => Some(p.clone()),
            RgbSpace::Srgb => builtin_rgb_cache(SRGB),
        };
        src.zip(dest)
            .and_then(|(s, d)| s.to_rgb_of(&d, &cmyk, intent, self.settings.bpc))
            .unwrap_or_else(|| self.srgb_to_rgb(self.cmyk_to_srgb(cmyk, intent == Intent::AbsoluteColorimetric)))
    }
    /// Whether separation can use this destination's selected intent without a numeric fallback.
    pub fn can_separate(&self, intent: Intent) -> bool {
        if let Some(separation) = &self.separation {
            return separation.can_separate(intent);
        }
        match &self.cmyk {
            CmykSpace::Icc(profile) => profile.from_srgb([0.5; 3], intent).is_some(),
            _ => true,
        }
    }

    /// The intent that colors separate into this space with where `intent` is asked for: that one, or
    /// relative colorimetric when the profile takes no colors with it. `None` when it takes colors with
    /// neither.
    pub fn separating_intent(&self, intent: Intent) -> Option<Intent> {
        [intent, Intent::RelativeColorimetric].into_iter().find(|intent| self.can_separate(*intent))
    }

    /// Display sRGB → working CMYK with `intent`.
    pub fn srgb_to_cmyk(&self, srgb: [f32; 3], intent: Intent) -> [f32; 4] {
        if let Some(separation) = &self.separation {
            return separation.srgb_to_cmyk(srgb, intent);
        }
        Self::srgb_to_cmyk_in(&self.cmyk, srgb, intent, self.settings.bpc)
    }

    /// Separate an image sample in standard sRGB. Loaded CMYK profiles use the same
    /// wide-gamut conversion and black-point compensation as for tagged image samples.
    /// Built-in CMYK spaces and unavailable transforms use the display sRGB separator.
    pub fn assumed_srgb_to_cmyk(&self, srgb: [f32; 3], intent: Intent) -> [f32; 4] {
        self.assumed_srgb_to_cmyk_with_status(srgb, intent).0
    }

    /// Separate an sRGB sample and indicate whether the ICC conversion skipped requested black-point compensation.
    pub fn assumed_srgb_to_cmyk_with_status(&self, srgb: [f32; 3], intent: Intent) -> ([f32; 4], bool) {
        if let Some(separation) = &self.separation {
            return separation.assumed_srgb_to_cmyk_with_status(srgb, intent);
        }
        if matches!(&self.cmyk, CmykSpace::Icc(_))
            && let Some(source) = builtin_rgb_cache(SRGB)
            && let Some(separated) = self.profile_to_cmyk_with_status(&source, &srgb, intent).filter(|(inks, _)| inks.iter().all(|v| v.is_finite()))
        {
            return separated;
        }
        (self.srgb_to_cmyk(srgb, intent), false)
    }

    /// Separate a tagged RGB or gray pixel into the working CMYK space with `intent`.
    /// Returns `None` when the profile cannot convert the pixel.
    pub fn profile_to_cmyk(&self, source: &IccProfile, values: &[f32], intent: Intent) -> Option<[f32; 4]> {
        self.profile_to_cmyk_with_status(source, values, intent).map(|(inks, _)| inks)
    }

    /// Separate a tagged pixel and indicate whether a required black point could not be measured.
    pub fn profile_to_cmyk_with_status(&self, source: &IccProfile, values: &[f32], intent: Intent) -> Option<([f32; 4], bool)> {
        if let Some(separation) = &self.separation {
            return separation.profile_to_cmyk_with_status(source, values, intent);
        }
        if source.kind == ProfileKind::Cmyk {
            return None;
        }
        let bpc = self.settings.bpc;
        match &self.cmyk {
            CmykSpace::Generic(g) => {
                let (lab, bpc_skipped) = source.to_d50_lab(values, intent, bpc)?;
                Some((g.from_lab(lab, intent, bpc && !bpc_skipped), bpc_skipped))
            }
            CmykSpace::Icc(dest) => source.to_cmyk_of_with_status(dest, values, intent, bpc),
            CmykSpace::Device => source.to_srgb_into(values, intent).map(|rgb| (naive_rgb_to_cmyk(rgb), false)),
        }
    }

    /// Media-relative Lab of a working-space CMYK colour.
    pub fn cmyk_to_lab(&self, cmyk: [f32; 4]) -> Lab {
        match &self.cmyk {
            CmykSpace::Generic(g) => g.to_lab_rel(cmyk.map(|v| v.clamp(0.0, 1.0))),
            _ => lab::srgb_to_lab(self.cmyk_to_srgb(cmyk, false)),
        }
    }
    /// Lab of working-space CMYK as it displays: [`Self::cmyk_to_lab`] plus, for the built-in
    /// Generic CMYK, the black-point compensation of [`Self::cmyk_to_srgb`] (its press black shows
    /// as black). Unclipped, for interpolating tables.
    pub fn cmyk_display_lab(&self, cmyk: [f32; 4]) -> Lab {
        match &self.cmyk {
            CmykSpace::Generic(g) => lab::xyz_to_lab(g.display_xyz(cmyk.map(|v| v.clamp(0.0, 1.0)), false, self.settings.bpc)),
            _ => self.cmyk_to_lab(cmyk),
        }
    }
    /// Lab → working CMYK with `intent`.
    pub fn lab_to_cmyk(&self, l: Lab, intent: Intent) -> [f32; 4] {
        if let Some(separation) = &self.separation {
            return separation.lab_to_cmyk(l, intent);
        }
        match &self.cmyk {
            CmykSpace::Generic(g) => g.from_lab(l, intent, self.settings.bpc),
            _ => self.srgb_to_cmyk(lab::lab_to_srgb(l), intent),
        }
    }

    /// Display sRGB of any colour.
    pub fn display_rgb(&self, c: &Color) -> [f32; 3] {
        match *c {
            Color::Rgb { r, g, b } => self.rgb_to_srgb([r, g, b]),
            Color::Cmyk { c, m, y, k } => self.cmyk_to_srgb([c, m, y, k], false),
            Color::Gray { k } => [1.0 - k.clamp(0.0, 1.0); 3],
            Color::Lab { l, a, b } => lab::lab_to_srgb(Lab::new(l, a, b)),
        }
    }

    /// CIE Lab (D50) of any colour.
    pub fn lab(&self, c: &Color) -> Lab {
        match *c {
            Color::Cmyk { c, m, y, k } => self.cmyk_display_lab([c, m, y, k]),
            Color::Lab { l, a, b } => Lab::new(l, a, b),
            _ => lab::srgb_to_lab(self.display_rgb(c)),
        }
    }

    /// Ink values of any colour in the working CMYK space (CMYK passes through; grey is K only;
    /// Lab separates from its own values).
    pub fn to_cmyk(&self, c: &Color, intent: Intent) -> [f32; 4] {
        match *c {
            Color::Cmyk { c, m, y, k } => [c, m, y, k],
            Color::Gray { k } => [0.0, 0.0, 0.0, k],
            Color::Rgb { .. } => self.srgb_to_cmyk(self.display_rgb(c), intent),
            Color::Lab { l, a, b } => self.lab_to_cmyk(Lab::new(l, a, b), intent),
        }
    }

    /// Convert `c` into `model` (a colour already in `model` is returned unchanged).
    pub fn convert(&self, c: &Color, model: Model, intent: Intent) -> Color {
        match (c, model) {
            (Color::Rgb { .. }, Model::Rgb)
            | (Color::Cmyk { .. }, Model::Cmyk)
            | (Color::Gray { .. }, Model::Gray)
            | (Color::Lab { .. }, Model::Lab) => *c,
            (_, Model::Lab) => {
                let Lab { l, a, b } = self.lab(c);
                Color::Lab { l, a, b }
            }
            (_, Model::Cmyk) => {
                let [c, m, y, k] = self.to_cmyk(c, intent);
                Color::Cmyk { c, m, y, k }
            }
            (Color::Cmyk { c, m, y, k }, Model::Rgb) => {
                let [r, g, b] = self.cmyk_to_rgb([*c, *m, *y, *k], intent);
                Color::Rgb { r, g, b }
            }
            (_, Model::Rgb) => {
                let [r, g, b] = self.srgb_to_rgb(self.display_rgb(c));
                Color::Rgb { r, g, b }
            }
            (Color::Rgb { .. } | Color::Cmyk { .. }, Model::Gray) => Color::from_display_rgb_in(self.display_rgb(c), model),
            (_, Model::Gray) => gray_of_lab(self.lab(c)),
        }
    }

    /// Colour from Lab (in the working RGB space).
    pub fn from_lab(&self, l: Lab) -> Color {
        let [r, g, b] = self.srgb_to_rgb(lab::lab_to_srgb(l));
        Color::Rgb { r, g, b }
    }

    /// An RGB or CMYK colour of this context's space as the colour of the same model in `dest`'s
    /// space that looks the same, converted with `intent` (Edit → Color Settings › Convert to
    /// Working Space). RGB converts directly from profile to profile, with this context's
    /// black-point compensation. CMYK converts between two loaded profiles through ProPhoto RGB
    /// ([`IccProfile::to_same_model_of`]), and through Lab when either space is built in: the Lab it
    /// displays as ([`Self::cmyk_display_lab`]), or for Absolute Colorimetric its absolute Lab. CMYK
    /// between two spaces that hold the same loaded profile stays as it is, under whatever names, and
    /// so do grey and Lab colours.
    pub fn convert_into(&self, dest: &Cms, c: &Color, intent: Intent) -> Color {
        self.convert_into_with_status(dest, c, intent).0
    }

    /// Convert a color and indicate whether the direct CMYK conversion skipped requested
    /// black-point compensation because a profile's black point could not be measured.
    pub fn convert_into_with_status(&self, dest: &Cms, c: &Color, intent: Intent) -> (Color, bool) {
        match *c {
            Color::Rgb { r, g, b } => {
                let icc = |s: &RgbSpace| match s {
                    RgbSpace::Icc(p) => Some(p.clone()),
                    RgbSpace::Srgb => builtin_rgb_cache(SRGB),
                };
                let [r, g, b] = icc(&self.rgb)
                    .zip(icc(&dest.rgb))
                    .and_then(|(s, d)| s.to_rgb_of(&d, &[r, g, b], intent, self.settings.bpc))
                    .unwrap_or_else(|| dest.srgb_to_rgb(self.rgb_to_srgb([r, g, b])));
                (Color::Rgb { r, g, b }, false)
            }
            // The profile's own tables, and the blacks of its two directions, would change the inks.
            Color::Cmyk { .. } if matches!(self.cmyk, CmykSpace::Icc(_)) && self.same_source_profile(dest, ProfileKind::Cmyk) => (*c, false),
            Color::Cmyk { c, m, y, k } => {
                let inks = [c, m, y, k].map(|v| v.clamp(0.0, 1.0));
                if let (CmykSpace::Icc(s), CmykSpace::Icc(d)) = (&self.cmyk, &dest.cmyk)
                    && let Some(([c, m, y, k], bpc_skipped)) = s.to_cmyk_of_with_status(d, &inks, intent, self.settings.bpc)
                {
                    return (Color::Cmyk { c, m, y, k }, bpc_skipped);
                }
                // Absolute colorimetry starts from the inks' absolute Lab, paper color included and
                // without black-point compensation; the other intents from the Lab they display as.
                let source_lab = match (&self.cmyk, intent) {
                    (CmykSpace::Generic(g), Intent::AbsoluteColorimetric) => g.to_lab_abs(inks),
                    (_, Intent::AbsoluteColorimetric) => lab::srgb_to_lab(self.cmyk_to_srgb(inks, true)),
                    _ => self.cmyk_display_lab(inks),
                };
                let [c, m, y, k] = dest.lab_to_cmyk(source_lab, intent);
                (Color::Cmyk { c, m, y, k }, false)
            }
            Color::Gray { .. } | Color::Lab { .. } => (*c, false),
        }
    }

    /// Whether the context's CMYK space has these ICC profile bytes.
    pub fn has_cmyk_icc(&self, bytes: &[u8]) -> bool {
        match &self.cmyk {
            CmykSpace::Icc(profile) => profile.has_bytes(bytes),
            _ => icc_bytes(&self.settings.cmyk).is_ok_and(|own| &*own == bytes),
        }
    }

    /// Express a colour from this context in another CMYK space.
    pub fn inks_in(&self, dest: &Cms, color: &Color, intent: Intent) -> [f32; 4] {
        match color {
            Color::Cmyk { .. } => dest.to_cmyk(&self.convert_into(dest, color, intent), intent),
            Color::Rgb { .. } => dest.srgb_to_cmyk(self.display_rgb(color), intent),
            _ => dest.to_cmyk(color, intent),
        }
    }

    /// Build a CMYK-to-CMYK table for two loaded ICC profiles using the requested intent and
    /// this context's black-point compensation. Returns `None` if the ICC conversion fails.
    pub fn cmyk_icc_lut(&self, dest: &Cms, intent: Intent) -> Option<CmykLut> {
        let (CmykSpace::Icc(source), CmykSpace::Icc(dest)) = (&self.cmyk, &dest.cmyk) else {
            return None;
        };
        let convert = |inks: [f32; 4]| source.to_same_model_of(dest, &inks, intent, self.settings.bpc)?.try_into().ok();
        let data = CmykLut::samples().map(convert).collect::<Option<_>>()?;
        Some(CmykLut { data })
    }

    /// How far (ΔE2000) the best CMYK reproduction of `c` is from `c` (0 for CMYK/grey colours).
    pub fn gamut_error(&self, c: &Color) -> f32 {
        match c {
            Color::Rgb { .. } | Color::Lab { .. } => {
                let src = self.lab(c);
                match &self.cmyk {
                    CmykSpace::Generic(g) => g.gamut_error(src, self.settings.bpc),
                    CmykSpace::Device => 0.0,
                    CmykSpace::Icc(_) => {
                        let back = self.cmyk_to_srgb(self.to_cmyk(c, Intent::RelativeColorimetric), false);
                        delta_e2000(src, lab::srgb_to_lab(back))
                    }
                }
            }
            Color::Cmyk { .. } | Color::Gray { .. } => 0.0,
        }
    }

    /// Gamut warning: can this color be printed in this context's CMYK space?
    pub fn out_of_gamut(&self, c: &Color) -> bool {
        self.gamut_error(c) > GAMUT_THRESHOLD
    }

    /// Soft-proof one display sRGB colour.
    pub fn proof_srgb(&self, srgb: [f32; 3], proof: &ProofSetup) -> [f32; 3] {
        let srgb = srgb.map(|v| v.clamp(0.0, 1.0));
        match &proof.target {
            ProofTarget::Srgb | ProofTarget::MonitorRgb => srgb,
            ProofTarget::LegacyMacRgb => srgb.map(|v| lab::linear_to_srgb(v.powf(1.8))),
            ProofTarget::Protanopia => simulate_cvd(srgb, &PROTANOPIA),
            ProofTarget::Deuteranopia => simulate_cvd(srgb, &DEUTERANOPIA),
            ProofTarget::Tritanopia => TRITANOPIA.simulate(srgb),
            ProofTarget::WorkingCmyk => {
                let working = self.working_cms();
                let cmyk = if proof.preserve_numbers { self.preserved_cmyk(srgb) } else { working.srgb_to_cmyk(srgb, proof.intent) };
                self.proof_cmyk_to_srgb(cmyk, proof)
            }
            ProofTarget::Cmyk(name) => match self.proof_cmyk_space(name) {
                Ok(sp) => {
                    let cmyk = if proof.preserve_numbers {
                        self.preserved_cmyk(srgb)
                    } else {
                        Self::srgb_to_cmyk_in(&sp, srgb, proof.intent, self.settings.bpc)
                    };
                    self.proof_cmyk_to_srgb(cmyk, proof)
                }
                Err(_) => srgb,
            },
            ProofTarget::Rgb(name) => match self.proof_rgb_space(name) {
                Ok(RgbSpace::Srgb) if !proof.preserve_numbers => srgb,
                Ok(RgbSpace::Srgb) => self.srgb_to_rgb(srgb).map(|v| v.clamp(0.0, 1.0)),
                Ok(RgbSpace::Icc(p)) => {
                    // The device's own numbers for the color: the document's RGB numbers unchanged,
                    // or the color converted into the device's space with the proof's intent.
                    let numbers = if proof.preserve_numbers {
                        self.srgb_to_rgb(srgb)
                    } else {
                        p.from_srgb(srgb, proof.intent).and_then(|v| Some([*v.first()?, *v.get(1)?, *v.get(2)?])).unwrap_or(srgb)
                    };
                    p.to_srgb(&numbers, Intent::RelativeColorimetric).unwrap_or(srgb)
                }
                Err(_) => srgb,
            },
        }
    }

    /// Display sRGB of color `c` proofed with Preserve Numbers on a CMYK or RGB device: its own
    /// numbers go to the device unchanged. A CMYK device takes a CMYK color's inks as they are, a
    /// gray as K only and another color's inks in this context's CMYK space (relative
    /// colorimetric); an RGB device takes an RGB color's numbers as they are and another color's
    /// numbers in this context's RGB space. Other targets proof the color's display sRGB
    /// ([`Self::proof_srgb`]).
    pub fn proof_color(&self, c: &Color, proof: &ProofSetup) -> [f32; 3] {
        if !proof.preserve_numbers {
            return self.proof_srgb(self.display_rgb(c), proof);
        }
        match &proof.target {
            // A device whose profile is not loaded leaves the color as it is, as for a pixel.
            ProofTarget::Cmyk(name) if self.proof_cmyk_space(name).is_err() => self.display_rgb(c),
            ProofTarget::WorkingCmyk | ProofTarget::Cmyk(_) => self.proof_cmyk_to_srgb(self.to_cmyk(c, Intent::RelativeColorimetric), proof),
            ProofTarget::Rgb(name) => {
                // A CMYK color converts straight into the RGB space, so a wide space keeps it.
                let numbers = match self.convert(c, Model::Rgb, Intent::RelativeColorimetric) {
                    Color::Rgb { r, g, b } => [r, g, b],
                    other => self.srgb_to_rgb(self.display_rgb(&other)),
                }
                .map(|v| v.clamp(0.0, 1.0));
                match self.proof_rgb_space(name) {
                    Ok(RgbSpace::Srgb) => numbers,
                    Ok(RgbSpace::Icc(p)) => p.to_srgb(&numbers, Intent::RelativeColorimetric).unwrap_or(numbers),
                    Err(_) => self.display_rgb(c),
                }
            }
            _ => self.proof_srgb(self.display_rgb(c), proof),
        }
    }

    /// The CMYK numbers display sRGB `srgb` has in this context's CMYK space (relative
    /// colorimetric), which Preserve CMYK Numbers sends to the simulated device unchanged: for
    /// pixels whose own numbers are not known (an RGB image's pixels, art drawn over other art).
    /// A color whose numbers are known proofs through [`Self::proof_color`].
    fn preserved_cmyk(&self, srgb: [f32; 3]) -> [f32; 4] {
        self.srgb_to_cmyk(srgb, Intent::RelativeColorimetric)
    }

    /// Display sRGB of CMYK inks in the proof's CMYK space (this context's CMYK space for RGB
    /// targets). Simulate Paper Color shows the paper's color and the press black (absolute
    /// colorimetric); else Simulate Black Ink shows the press black as the dark gray it prints
    /// (media-relative, without black-point compensation).
    pub fn proof_cmyk_to_srgb(&self, cmyk: [f32; 4], proof: &ProofSetup) -> [f32; 3] {
        let black = proof.simulate_black && !proof.simulate_paper;
        match &proof.target {
            ProofTarget::Cmyk(name) => match self.proof_cmyk_space(name) {
                Ok(sp) if black => Self::black_ink_srgb(&sp, cmyk),
                Ok(sp) => Self::cmyk_to_srgb_in(&sp, cmyk, proof.simulate_paper, self.settings.bpc),
                Err(_) => self.cmyk_to_srgb(cmyk, proof.simulate_paper),
            },
            ProofTarget::WorkingCmyk if black => Self::black_ink_srgb(&self.working_cms().cmyk, cmyk),
            ProofTarget::WorkingCmyk => self.working_cms().cmyk_to_srgb(cmyk, proof.simulate_paper),
            _ => self.cmyk_to_srgb(cmyk, proof.simulate_paper),
        }
    }

    /// Display sRGB of `cmyk` in `space`, media-relative and without black-point compensation, so
    /// the darkest ink the space prints shows as the gray it is rather than as black.
    fn black_ink_srgb(space: &CmykSpace, cmyk: [f32; 4]) -> [f32; 3] {
        let cmyk = cmyk.map(|v| v.clamp(0.0, 1.0));
        if let CmykSpace::Icc(p) = space
            && let Some(srgb) = builtin_rgb_cache(SRGB)
            && let Some(v) = p.to_rgb_of(&srgb, &cmyk, Intent::RelativeColorimetric, false)
        {
            return v;
        }
        Self::cmyk_to_srgb_in(space, cmyk, false, false)
    }

    /// The context of the working settings: the one [`use_document_profiles`] put a document's
    /// profiles in place of, else this one.
    fn working_cms(&self) -> &Cms {
        self.working.as_deref().unwrap_or(self)
    }

    /// A cached 3-D lookup table implementing [`Cms::proof_srgb`] for 8-bit pixels.
    pub fn proof_lut(&self, proof: &ProofSetup) -> Arc<ProofLut> {
        let (device, generation) = loop {
            let generation = profiles_generation();
            let device = self.resolved_proof(proof);
            if generation == profiles_generation() {
                break (device, generation);
            }
        };
        let target = match device.proof_space.as_ref() {
            Some(ProofSpace::Rgb(_, space)) => space.as_ref().ok().map(RgbSpace::proof_key),
            Some(ProofSpace::Cmyk(name, space)) => space.as_ref().ok().map(|space| space.proof_key(name)),
            None => None,
        };
        let working = device.working_cms();
        let key = ProofCacheKey {
            generation,
            proof: proof.clone(),
            rgb: device.rgb.proof_key(),
            cmyk: device.cmyk.proof_key(&device.settings.cmyk),
            working_cmyk: working.cmyk.proof_key(&working.settings.cmyk),
            bpc: [device.settings.bpc, working.settings.bpc],
            target,
        };
        let mut cache = PROOF_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, l)) = cache.iter().find(|(k, _)| *k == key) {
            return l.clone();
        }
        let lut = Arc::new(ProofLut::build(|sample| device.proof_srgb(sample, proof)));
        if cache.len() >= 8 {
            cache.remove(0);
        }
        cache.push((key, lut.clone()));
        lut
    }
}

#[derive(PartialEq, Eq)]
enum ProofProfileKey {
    Srgb,
    GenericCmyk(String),
    DeviceCmyk,
    Icc(u64),
}

impl RgbSpace {
    fn proof_key(&self) -> ProofProfileKey {
        match self {
            Self::Srgb => ProofProfileKey::Srgb,
            Self::Icc(profile) => ProofProfileKey::Icc(profile.cache_id()),
        }
    }
}

impl CmykSpace {
    fn proof_key(&self, name: &str) -> ProofProfileKey {
        match self {
            Self::Generic(_) => ProofProfileKey::GenericCmyk(name.to_owned()),
            Self::Device => ProofProfileKey::DeviceCmyk,
            Self::Icc(profile) => ProofProfileKey::Icc(profile.cache_id()),
        }
    }
}

#[derive(PartialEq)]
struct ProofCacheKey {
    generation: u64,
    proof: ProofSetup,
    rgb: ProofProfileKey,
    cmyk: ProofProfileKey,
    working_cmyk: ProofProfileKey,
    bpc: [bool; 2],
    target: Option<ProofProfileKey>,
}

static PROOF_CACHE: Mutex<Vec<(ProofCacheKey, Arc<ProofLut>)>> = Mutex::new(Vec::new());

fn clear_proof_cache() {
    PROOF_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub(crate) fn naive_cmyk_to_rgb([c, m, y, k]: [f32; 4]) -> [f32; 3] {
    [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)]
}

pub(crate) fn naive_rgb_to_cmyk([r, g, b]: [f32; 3]) -> [f32; 4] {
    let k = 1.0 - r.max(g).max(b);
    if k >= 1.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [(1.0 - r - k) / (1.0 - k), (1.0 - g - k) / (1.0 - k), (1.0 - b - k) / (1.0 - k), k]
}

// Machado, Oliveira & Fernandes (2009) dichromacy simulation matrices (severity 1.0, linear RGB).
const PROTANOPIA: [[f32; 3]; 3] = [[0.152_286, 1.052_583, -0.204_868], [0.114_503, 0.786_281, 0.099_216], [-0.003_882, -0.048_116, 1.051_998]];
const DEUTERANOPIA: [[f32; 3]; 3] = [[0.367_322, 0.860_646, -0.227_968], [0.280_085, 0.672_501, 0.047_413], [-0.011_820, 0.042_940, 0.968_881]];

fn simulate_cvd(srgb: [f32; 3], m: &[[f32; 3]; 3]) -> [f32; 3] {
    lab::mat_mul(m, lab::srgb_linear(srgb)).map(|v| lab::linear_to_srgb(v.clamp(0.0, 1.0)))
}

// Tritanopia: Brettel, Viénot & Mollon (1997), "Computerized simulation of color appearance for
// dichromats", JOSA A 14(10), 2647-2655, https://doi.org/10.1364/JOSAA.14.002647. A color keeps its
// L and M cone responses, and its S response is replaced so that it lies on one of two half-planes in
// LMS space. Both half-planes contain the neutral axis (black to the display's white, so grays keep
// their value); one passes through the 485 nm spectral color and the other through the 660 nm one. A
// color uses the half-plane on its own side of the plane through the neutral axis and the S axis.
// The matrices are computed at compile time from these inputs:
// - linear sRGB → CIE XYZ: IEC 61966-2-1 (D65);
// - CIE XYZ → LMS: Smith & Pokorny (1975), as printed in https://daltonlens.org/understanding-cvd-simulation/;
// - the 485 nm and 660 nm colors: the Judd-Vos color matching functions,
//   http://www.cvrl.org/database/data/cmfs/ciexyzjv.csv.
const LINEAR_SRGB_TO_XYZ: [[f64; 3]; 3] = [[0.4124, 0.3576, 0.1805], [0.2126, 0.7152, 0.0722], [0.0193, 0.1192, 0.9505]];
const XYZ_TO_LMS: [[f64; 3]; 3] = [[0.155_14, 0.543_12, -0.032_86], [-0.155_14, 0.456_84, 0.032_86], [0.0, 0.0, 0.016_08]];
const XYZ_485_NM: [f64; 3] = [0.056_985, 0.169_87, 0.586_4];
const XYZ_660_NM: [f64; 3] = [0.161_61, 0.061, 0.000_011_906];
const TRITANOPIA: Dichromat = Dichromat::tritanope();

/// A dichromat simulation with two half-planes, as matrices on linear sRGB. `near` applies to colors
/// whose dot product with `side` is 0 or more, and `far` applies to the others.
struct Dichromat {
    side: [f32; 3],
    near: [[f32; 3]; 3],
    far: [[f32; 3]; 3],
}

impl Dichromat {
    const fn tritanope() -> Self {
        let to_lms = mat3_mul(&XYZ_TO_LMS, &LINEAR_SRGB_TO_XYZ);
        let to_rgb = mat3_inverse(&to_lms);
        let white = mat3_apply(&to_lms, [1.0; 3]);
        let a485 = mat3_apply(&XYZ_TO_LMS, XYZ_485_NM);
        let a660 = mat3_apply(&XYZ_TO_LMS, XYZ_660_NM);
        let mut side = cross(white, [0.0, 0.0, 1.0]);
        if dot(side, a485) < 0.0 {
            side = [-side[0], -side[1], -side[2]];
        }
        // A color on the 485 nm side lands on that half-plane.
        let near = mat3_mul(&to_rgb, &mat3_mul(&keep_lm_on_plane(cross(white, a485)), &to_lms));
        let far = mat3_mul(&to_rgb, &mat3_mul(&keep_lm_on_plane(cross(white, a660)), &to_lms));
        // `side · lms(rgb)` is `(to_lmsᵀ · side) · rgb`.
        let t = &to_lms;
        let side_rgb = [
            t[0][0] * side[0] + t[1][0] * side[1] + t[2][0] * side[2],
            t[0][1] * side[0] + t[1][1] * side[1] + t[2][1] * side[2],
            t[0][2] * side[0] + t[1][2] * side[1] + t[2][2] * side[2],
        ];
        Dichromat { side: vec3_f32(side_rgb), near: mat3_f32(&near), far: mat3_f32(&far) }
    }

    fn simulate(&self, srgb: [f32; 3]) -> [f32; 3] {
        let rgb = lab::srgb_linear(srgb);
        let s = self.side;
        let m = if s[0] * rgb[0] + s[1] * rgb[1] + s[2] * rgb[2] >= 0.0 { &self.near } else { &self.far };
        lab::mat_mul(m, rgb).map(|v| lab::linear_to_srgb(v.clamp(0.0, 1.0)))
    }
}

/// LMS → LMS: keeps L and M and sets S so the result lies in the plane with normal `n`.
const fn keep_lm_on_plane(n: [f64; 3]) -> [[f64; 3]; 3] {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-n[0] / n[2], -n[1] / n[2], 0.0]]
}

const fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

const fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

const fn mat3_apply(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

const fn mat3_mul(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    let mut i = 0;
    while i < 3 {
        out[i] = [dot(a[i], [b[0][0], b[1][0], b[2][0]]), dot(a[i], [b[0][1], b[1][1], b[2][1]]), dot(a[i], [b[0][2], b[1][2], b[2][2]])];
        i += 1;
    }
    out
}

const fn mat3_inverse(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let c0 = cross(m[1], m[2]);
    let c1 = cross(m[2], m[0]);
    let c2 = cross(m[0], m[1]);
    let det = dot(m[0], c0);
    [[c0[0] / det, c1[0] / det, c2[0] / det], [c0[1] / det, c1[1] / det, c2[1] / det], [c0[2] / det, c1[2] / det, c2[2] / det]]
}

const fn vec3_f32(v: [f64; 3]) -> [f32; 3] {
    [v[0] as f32, v[1] as f32, v[2] as f32]
}

const fn mat3_f32(m: &[[f64; 3]; 3]) -> [[f32; 3]; 3] {
    [vec3_f32(m[0]), vec3_f32(m[1]), vec3_f32(m[2])]
}

/// View → Proof Setup target.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "profile", rename_all = "camelCase")]
pub enum ProofTarget {
    /// Working CMYK.
    #[default]
    WorkingCmyk,
    /// A specific CMYK profile (Customize…).
    Cmyk(String),
    /// A specific RGB profile (Customize…): the color as that RGB device shows it.
    Rgb(String),
    /// Legacy Macintosh RGB (Gamma 1.8).
    LegacyMacRgb,
    /// Internet Standard RGB (sRGB).
    Srgb,
    /// Monitor RGB (no simulation).
    MonitorRgb,
    /// Colour blindness — protanopia type.
    Protanopia,
    /// Colour blindness — deuteranopia type.
    Deuteranopia,
    /// Color blindness, tritanopia type.
    Tritanopia,
}

impl ProofTarget {
    pub fn parse(s: &str) -> Option<Self> {
        if let Some(p) = s.strip_prefix("cmyk:") {
            return Some(ProofTarget::Cmyk(p.to_string()));
        }
        if let Some(p) = s.strip_prefix("rgb:") {
            return Some(ProofTarget::Rgb(p.to_string()));
        }
        Some(match s {
            "workingCmyk" | "cmyk" => ProofTarget::WorkingCmyk,
            "legacyMacRgb" | "macRgb" => ProofTarget::LegacyMacRgb,
            "srgb" | "sRGB" => ProofTarget::Srgb,
            "monitorRgb" | "monitor" => ProofTarget::MonitorRgb,
            "protanopia" => ProofTarget::Protanopia,
            "deuteranopia" => ProofTarget::Deuteranopia,
            "tritanopia" => ProofTarget::Tritanopia,
            _ => return None,
        })
    }
    pub fn id(&self) -> String {
        match self {
            ProofTarget::WorkingCmyk => "workingCmyk".into(),
            ProofTarget::Cmyk(p) => format!("cmyk:{p}"),
            ProofTarget::Rgb(p) => format!("rgb:{p}"),
            ProofTarget::LegacyMacRgb => "legacyMacRgb".into(),
            ProofTarget::Srgb => "srgb".into(),
            ProofTarget::MonitorRgb => "monitorRgb".into(),
            ProofTarget::Protanopia => "protanopia".into(),
            ProofTarget::Deuteranopia => "deuteranopia".into(),
            ProofTarget::Tritanopia => "tritanopia".into(),
        }
    }
    /// Whether the target simulates a CMYK press (separations make sense).
    pub fn is_cmyk(&self) -> bool {
        matches!(self, ProofTarget::WorkingCmyk | ProofTarget::Cmyk(_))
    }
}

/// View → Proof Setup / Proof Colors / Separations Preview state for rendering.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofSetup {
    pub target: ProofTarget,
    pub intent: Intent,
    /// Simulate Paper Color (absolute colorimetric display of the press).
    #[serde(default)]
    pub simulate_paper: bool,
    /// Preserve CMYK Numbers (a CMYK device) or Preserve RGB Numbers (an RGB device): the colors'
    /// numbers go to the device unchanged instead of being converted into its space with
    /// `intent`.
    #[serde(default)]
    pub preserve_numbers: bool,
    /// Simulate Black Ink: the press black shows as the dark gray it prints (a CMYK device; implied
    /// by `simulate_paper`).
    #[serde(default)]
    pub simulate_black: bool,
    /// Separations Preview: names of the visible plates ("Cyan", "Magenta", "Yellow", "Black",
    /// spot swatch names). `None` = normal composite proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub separations: Option<Vec<String>>,
    /// Separations Preview shows every plate of the document drawn, whatever names `separations`
    /// lists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub every_plate: bool,
}

/// Process plate names in order.
pub const PROCESS_PLATES: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];

const LUT_N: usize = 17;

/// A 17³ RGB → RGB lookup table with trilinear interpolation.
pub struct ProofLut {
    data: Vec<[f32; 3]>,
}

impl ProofLut {
    pub fn build(f: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        let n = LUT_N;
        let mut data = Vec::with_capacity(n * n * n);
        for r in 0..n {
            for g in 0..n {
                for b in 0..n {
                    let s = (n - 1) as f32;
                    data.push(f([r as f32 / s, g as f32 / s, b as f32 / s]));
                }
            }
        }
        Self { data }
    }
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let n = LUT_N;
        let s = (n - 1) as f32;
        let p = rgb.map(|v| v.clamp(0.0, 1.0) * s);
        let i = p.map(|v| (v.floor() as usize).min(n - 2));
        let t = [p[0] - i[0] as f32, p[1] - i[1] as f32, p[2] - i[2] as f32];
        let at = |r: usize, g: usize, b: usize| self.data[(r * n + g) * n + b];
        let mut out = [0.0f32; 3];
        for (dr, wr) in [(0, 1.0 - t[0]), (1, t[0])] {
            for (dg, wg) in [(0, 1.0 - t[1]), (1, t[1])] {
                for (db, wb) in [(0, 1.0 - t[2]), (1, t[2])] {
                    let w = wr * wg * wb;
                    if w == 0.0 {
                        continue;
                    }
                    let v = at(i[0] + dr, i[1] + dg, i[2] + db);
                    for c in 0..3 {
                        out[c] += w * v[c];
                    }
                }
            }
        }
        out
    }
    pub fn apply8(&self, rgb: [u8; 3]) -> [u8; 3] {
        self.apply(rgb.map(|v| v as f32 / 255.0)).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

/// A 17⁴ CMYK → four values lookup table with quadrilinear interpolation: ink amounts to a
/// colour (XYZ, RGB, or CMYK in another space).
pub struct CmykLut {
    data: Vec<[f32; 4]>,
}

impl CmykLut {
    pub fn build(f: impl Fn([f32; 4]) -> [f32; 4]) -> Self {
        Self { data: Self::samples().map(f).collect() }
    }

    fn samples() -> impl Iterator<Item = [f32; 4]> {
        let s = (LUT_N - 1) as f32;
        (0..LUT_N.pow(4)).map(move |i| {
            let n2 = LUT_N * LUT_N;
            let n3 = n2 * LUT_N;
            [i / n3, i / n2 % LUT_N, i / LUT_N % LUT_N, i % LUT_N].map(|v| v as f32 / s)
        })
    }

    pub fn apply(&self, inks: [f32; 4]) -> [f32; 4] {
        const STRIDE: [usize; 4] = [LUT_N * LUT_N * LUT_N, LUT_N * LUT_N, LUT_N, 1];
        let p = inks.map(|v| v.clamp(0.0, 1.0) * (LUT_N - 1) as f32);
        let i = p.map(|v| (v as usize).min(LUT_N - 2));
        let base: usize = (0..4).map(|d| i[d] * STRIDE[d]).sum();
        let mut out = [0.0f32; 4];
        for corner in 0..16 {
            let (mut w, mut at) = (1.0f32, base);
            for d in 0..4 {
                let t = p[d] - i[d] as f32;
                if corner >> d & 1 == 1 {
                    w *= t;
                    at += STRIDE[d];
                } else {
                    w *= 1.0 - t;
                }
            }
            if w > 0.0 {
                for (o, v) in out.iter_mut().zip(self.data[at]) {
                    *o += w * v;
                }
            }
        }
        out
    }

    /// [`Self::apply`] to 8-bit ink amounts, for 8-bit values.
    pub fn apply8(&self, inks: [u8; 4]) -> [u8; 4] {
        self.apply(inks.map(|v| v as f32 / 255.0)).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

// ---------- the active (process-wide) settings ----------

#[derive(Clone)]
struct ActiveCms {
    cms: Arc<Cms>,
    /// The front document's assignments, including profiles currently using a fallback.
    requested: [Option<String>; 2],
}

static ACTIVE: RwLock<Option<ActiveCms>> = RwLock::new(None);
static WORKING: RwLock<Option<Arc<Cms>>> = RwLock::new(None);
const RGB_IS_SRGB: u8 = 1;
const CMYK_IS_DEVICE: u8 = 2;
const SCOPED_SET: u8 = 4;
const ACTIVE_FLAG_BITS: u32 = 2;
// The low bits hold the flags and the high bits hold the active context's profile generation.
static ACTIVE_FLAGS: AtomicU64 = AtomicU64::new(RGB_IS_SRGB as u64);

fn discovery_profile_name(name: &str) -> Option<&str> {
    let name = canonical_name(name);
    (document_profile_name(name).is_none() && !registered_or_builtin(name)).then_some(name)
}

thread_local! {
    /// The settings [`with_active`] put in place of the active settings on this thread.
    static SCOPED: RefCell<Option<Arc<Cms>>> = const { RefCell::new(None) };
    /// The conversion flags of [`SCOPED`], with [`SCOPED_SET`] when a context is present.
    static SCOPED_FLAGS: Cell<u8> = const { Cell::new(0) };
}

/// The active color-management context: the working settings, with the profiles
/// [`use_document_profiles`] last put in place of the working spaces. Inside [`with_active`] on
/// this thread: the settings it was given.
pub fn active() -> Arc<Cms> {
    if SCOPED_FLAGS.with(Cell::get) & SCOPED_SET != 0
        && let Some(c) = SCOPED.with(|s| s.borrow().clone())
    {
        return c;
    }
    installed::refresh_document_if_due();
    installed()
}

/// The settings [`with_active`] has in effect on this thread, to carry to another thread that does
/// part of the work; `None` outside it.
pub fn scoped() -> Option<Arc<Cms>> {
    SCOPED.with(|s| s.borrow().clone())
}

/// The active settings of the process, as [`use_document_profiles`] or [`set_active`] last put them
/// in place.
fn installed() -> Arc<Cms> {
    let previous = {
        let active = ACTIVE.read().unwrap_or_else(|e| e.into_inner());
        if let Some(current) = active.as_ref().filter(|current| current.cms.generation == profiles_generation()) {
            return current.cms.clone();
        }
        active.clone()
    };
    let old = previous.unwrap_or_else(|| {
        let mut active = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
        let current = active.get_or_insert_with(|| ActiveCms { cms: Arc::new(Cms::default()), requested: [None, None] });
        publish_active(current);
        current.clone()
    });
    if old.cms.generation == profiles_generation() {
        return old.cms;
    }
    let [rgb, cmyk] = old.requested.each_ref().map(|name| name.as_deref());
    // Every thread gets this context, so it is made from the profiles the app has now.
    let next = RetainedProfile::with_lookups(Vec::new(), || document_context(rgb, cmyk));
    let mut active = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
    if let Some(current) = active.as_mut().filter(|current| Arc::ptr_eq(&current.cms, &old.cms) && current.requested == old.requested) {
        current.cms = next.clone();
        publish_active(current);
    }
    active.as_ref().map(|current| current.cms.clone()).unwrap_or(next)
}

pub fn active_settings() -> ColorSettings {
    active().settings.clone()
}

/// The color-management context of Edit → Color Settings (the working spaces, intent and black
/// point compensation), as [`set_active`] last set them, whatever profiles a document is assigned.
/// Inside [`with_active`] on this thread: the working settings of the settings it was given.
pub fn working() -> Arc<Cms> {
    if SCOPED_FLAGS.with(Cell::get) & SCOPED_SET != 0
        && let Some(c) = SCOPED.with(|s| s.borrow().clone())
    {
        return c.working.clone().unwrap_or(c);
    }
    installed_working()
}

/// The working settings of the process, as [`set_active`] last set them.
fn installed_working() -> Arc<Cms> {
    let previous = { WORKING.read().unwrap_or_else(|e| e.into_inner()).clone() };
    let old = previous.unwrap_or_else(|| WORKING.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Arc::new(Cms::default())).clone());
    if old.generation == profiles_generation() {
        return old;
    }
    // Every thread gets this context, so it is made from the profiles the app has now.
    let Ok(next) = RetainedProfile::with_lookups(Vec::new(), || {
        Cms::new(&reconcile_working_settings(&old.settings, installed::disabled_for_process(), |name, kind| validate_profile(name, kind).is_ok()))
    }) else {
        return old;
    };
    let next = Arc::new(next);
    let mut working = WORKING.write().unwrap_or_else(|e| e.into_inner());
    if working.as_ref().is_some_and(|c| Arc::ptr_eq(c, &old)) {
        *working = Some(next.clone());
    }
    working.as_ref().cloned().unwrap_or(next)
}

/// Only the deliberate process-wide OS opt-out replaces unavailable working spaces. Temporary
/// lookup failures otherwise retain their settings so that a later lookup can recover.
fn reconcile_working_settings(settings: &ColorSettings, os_disabled: bool, available: impl Fn(&str, ProfileKind) -> bool) -> ColorSettings {
    let mut next = settings.clone();
    if os_disabled {
        if !available(&next.rgb, ProfileKind::Rgb) {
            next.rgb = SRGB.into();
        }
        if !available(&next.cmyk, ProfileKind::Cmyk) {
            next.cmyk = GENERIC_CMYK.into();
        }
    }
    next
}

/// The settings of [`working`].
pub fn working_settings() -> ColorSettings {
    working().settings.clone()
}

/// Replace the working settings (Edit → Color Settings) and make them the active settings (fails,
/// leaving both unchanged, if a profile is unknown or the RGB policy is Preserve Numbers).
pub fn set_active(settings: &ColorSettings) -> Result<(), CmsError> {
    if !Policy::RGB.contains(&settings.rgb_policy) {
        return Err(CmsError::Unsupported(format!("the RGB policy can't be {}", settings.rgb_policy.id())));
    }
    let cms = Arc::new(Cms::new(settings)?);
    *WORKING.write().unwrap_or_else(|e| e.into_inner()) = Some(cms.clone());
    install(cms, [None, None]);
    Ok(())
}

/// Make the working settings the active settings, with the profiles a document is assigned
/// (`None`: none) in place of the working spaces. An assigned profile that is not available, or
/// is not of its model, leaves the working space. The working settings stay as they are. True when
/// the active settings changed.
pub fn use_document_profiles(rgb: Option<&str>, cmyk: Option<&str>) -> bool {
    let published = ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|active| active.cms.clone());
    let old = published.unwrap_or_else(installed);
    let next = document_context(rgb, cmyk);
    let changed = next.settings != old.settings;
    install(next, [rgb.map(str::to_owned), cmyk.map(str::to_owned)]);
    changed
}

/// Select assignments and construct their context in one profile generation.
fn document_context(rgb: Option<&str>, cmyk: Option<&str>) -> Arc<Cms> {
    document_context_selecting(rgb, cmyk, || {})
}

fn document_context_selecting(rgb: Option<&str>, cmyk: Option<&str>, mut after_selection: impl FnMut()) -> Arc<Cms> {
    loop {
        let generation = profiles_generation();
        let working = installed_working();
        let settings = document_settings(&working.settings, rgb, cmyk);
        after_selection();
        // Repeated command syncs must retain the context identity used by rendering caches.
        // Validate assignments first so pending profiles can still recover, and only reuse a
        // context from this generation and these working spaces.
        let reusable =
            ACTIVE.read().unwrap_or_else(|e| e.into_inner()).as_ref().map(|active| active.cms.clone()).filter(|cms| {
                cms.generation == generation && cms.settings == settings && cms.working.as_ref().is_some_and(|w| Arc::ptr_eq(w, &working))
            });
        let next = if settings == working.settings && working.generation == generation {
            working
        } else if let Some(cms) = reusable {
            cms
        } else {
            let rgb = if settings.rgb == working.settings.rgb { Ok(working.rgb.clone()) } else { rgb_space(&settings.rgb) };
            let cmyk = if settings.cmyk == working.settings.cmyk { Ok(working.cmyk.clone()) } else { cmyk_space(&settings.cmyk) };
            match (rgb, cmyk) {
                (Ok(rgb), Ok(cmyk)) => Arc::new(Cms { settings, rgb, cmyk, working: Some(working), separation: None, generation, proof_space: None }),
                _ => working,
            }
        };
        if generation == profiles_generation() {
            return next;
        }
    }
}

/// The working settings `working` with the profiles a document is assigned (`None`: none) in place
/// of the working spaces, as [`use_document_profiles`] takes them.
fn document_settings(working: &ColorSettings, rgb: Option<&str>, cmyk: Option<&str>) -> ColorSettings {
    let mut st = working.clone();
    if let Some(name) = rgb.filter(|name| validate_profile(name, ProfileKind::Rgb).is_ok()) {
        st.rgb = canonical_name(name).into();
    }
    if let Some(name) = cmyk.filter(|name| validate_profile(name, ProfileKind::Cmyk).is_ok()) {
        st.cmyk = canonical_name(name).into();
    }
    st
}

/// How many live contexts [`for_document`] can reuse.
const DOCUMENT_CONTEXTS: usize = 8;

/// The color-management context a document assigned the profiles `rgb` and `cmyk` (`None`: none)
/// draws through: the one [`use_document_profiles`] would make active for it. A context that is the
/// active or the working one is that one; other live contexts are reused for the same working
/// settings and loaded profiles. Weak cache entries let unused contexts release their carried
/// profile data. A profile that cannot be loaded gives the working settings.
pub fn for_document(rgb: Option<&str>, cmyk: Option<&str>) -> Arc<Cms> {
    static KEPT: Mutex<Vec<(u64, Weak<Cms>)>> = Mutex::new(Vec::new());
    let next = document_context(rgb, cmyk);
    // A context made with this thread's retained profiles is not shared with the other threads.
    if RETAINED_PROFILES.with(|kept| !kept.borrow().is_empty()) {
        return next;
    }
    let installed = installed();
    if next.settings == installed.settings && next.generation == installed.generation {
        return installed;
    }
    let Some(working) = next.working.as_ref() else { return next };
    let generation = next.generation;
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|(g, c)| *g == generation && c.upgrade().is_some_and(|c| c.working.as_ref().is_some_and(|w| Arc::ptr_eq(w, working))));
    if let Some(c) = kept.iter().filter_map(|(_, c)| c.upgrade()).find(|c| c.settings == next.settings) {
        return c;
    }
    let cms = next;
    if kept.len() >= DOCUMENT_CONTEXTS {
        kept.remove(0);
    }
    kept.push((generation, Arc::downgrade(&cms)));
    cms
}

/// Run `f` with `cms` as the active settings on this thread ([`active`], [`crate::Color::to_rgb`]
/// and the conversions that read them), as when drawing a document other than the front one
/// through its own profiles, and with the working settings `cms` was made from as the working
/// settings ([`working`]): the ones [`for_document`] put the document's profiles in place of, else
/// `cms` itself. A [`set_active`] while `f` runs, on any thread, does not change either on this
/// thread. Other threads, and this thread after `f`, keep the settings they had.
pub fn with_active<R>(cms: Arc<Cms>, f: impl FnOnce() -> R) -> R {
    /// Puts back the settings this thread had before, when `f` returns or unwinds.
    struct Restore(Option<Arc<Cms>>, u8);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPED.with(|s| *s.borrow_mut() = self.0.take());
            SCOPED_FLAGS.with(|c| c.set(self.1));
        }
    }
    let flags = SCOPED_SET | conversion_flags(&cms);
    let before = SCOPED.with(|s| s.borrow_mut().replace(cms));
    let _restore = Restore(before, SCOPED_FLAGS.with(|c| c.replace(flags)));
    f()
}

fn install(cms: Arc<Cms>, requested: [Option<String>; 2]) {
    let mut active = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
    let current = active.insert(ActiveCms { cms, requested });
    publish_active(current);
}

// The caller holds the ACTIVE write lock.
fn publish_active(current: &ActiveCms) {
    let names = [&current.cms.settings.rgb, &current.cms.settings.cmyk];
    let unresolved =
        std::array::from_fn(|index| current.requested[index].as_deref().and_then(discovery_profile_name).filter(|name| *name != names[index]));
    installed::track_document_assignments(unresolved);
    let flags = conversion_flags(&current.cms);
    ACTIVE_FLAGS.store((current.cms.generation << ACTIVE_FLAG_BITS) | u64::from(flags), Ordering::Release);
    #[cfg(test)]
    if let Some(observe) = AFTER_ACTIVE_PUBLISH.with(|hook| hook.borrow_mut().take()) {
        observe();
    }
}

#[cfg(test)]
thread_local! {
    static AFTER_ACTIVE_PUBLISH: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

fn conversion_flags(cms: &Cms) -> u8 {
    let rgb = if cms.rgb_is_srgb() { RGB_IS_SRGB } else { 0 };
    let cmyk = if cms.cmyk_is_device() { CMYK_IS_DEVICE } else { 0 };
    rgb | cmyk
}

fn active_conversion_flags() -> u8 {
    let scoped = SCOPED_FLAGS.with(Cell::get);
    if scoped & SCOPED_SET != 0 {
        return scoped;
    }
    installed::refresh_document_if_due();
    let published = ACTIVE_FLAGS.load(Ordering::Acquire);
    if published >> ACTIVE_FLAG_BITS == profiles_generation() {
        return (published as u8) & (RGB_IS_SRGB | CMYK_IS_DEVICE);
    }
    conversion_flags(&installed())
}

/// Fast path for [`Color::to_rgb`]: RGB values need no conversion when the active RGB space is sRGB.
pub(crate) fn rgb_is_srgb() -> bool {
    active_conversion_flags() & RGB_IS_SRGB != 0
}
pub(crate) fn cmyk_is_device() -> bool {
    active_conversion_flags() & CMYK_IS_DEVICE != 0
}

/// The gray that shows as the neutral of the same L* as `lab`. Its ink is one minus the display
/// value of that neutral.
pub(crate) fn gray_of_lab(lab: Lab) -> Color {
    let v = lab::xyz_to_srgb(lab::lab_to_xyz(Lab::new(lab.l, 0.0, 0.0)))[1];
    Color::Gray { k: (1.0 - v).clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_icc;
#[cfg(test)]
mod tests_measured;
