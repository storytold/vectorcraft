//! Which graphics adapter the window renders with (#306, #502), and what happens when it can't
//! show the window.
//!
//! Adapter ranking and saved choices belong to `craft_gpu_device`. The app supplies only its
//! display/compositor safety context for Automatic, explicit debug environment choices, and
//! exclusions for adapters that failed to present this window. eframe still owns the device.
//!
//! A failed or hung startup is retried without its exact adapter. Each restart adds that full
//! adapter key's SHA256 fingerprint, so it cannot keep retrying the same device. A locked, bounded start record also
//! catches driver crashes that end the process before Rust can handle them. Crash history is
//! scoped to fingerprints of the app version and complete shared preference, not an adapter's display label.
//! The existing first-frame watchdog and platform-specific listing recovery remain app policy.
//!
//! When no adapter is picked at all, because none is left or no graphics backend started (wgpu
//! needs Vulkan, OpenGL 3.3 or OpenGL ES 3.0, and the driver of Intel's Ironlake graphics offers
//! none of them, so the window's surface failed "for any enabled backend" with no backend listed,
//! #2654), Linux and the BSDs start once more on Mesa's software renderer ([`Software`]). macOS
//! starts once more with eframe's OpenGL renderer, which draws through the system's OpenGL: Metal
//! is wgpu's only backend there, and a GPU without Metal support lists no adapter at all (#11042).
//! After that, the error that ends the app says what the graphics driver needs.
//!
use std::io::{Read as _, Seek as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use craft_gpu_device::{AdapterKey, Candidate, Notice, Preference};
use eframe::egui_wgpu::NativeAdapterSelectorMethod;
#[cfg(any(windows, test))]
use eframe::wgpu::DeviceType;
use eframe::wgpu::{self, Backend, Backends, PowerPreference};
use sha2::{Digest, Sha256};

/// Complete-key SHA256 fingerprints left out after a failure in this restart chain. New starts
/// write a JSON array of fingerprint strings. Old structured full-key arrays remain readable;
/// old comma-separated labels apply only when unambiguous. This is internal recovery state,
/// not a saved user preference.
pub const SKIP_ENV: &str = "VECTORCRAFT_GPU_SKIP";

/// The file in the log folder that records each start of the window until its first frame
/// reaches the screen, and the adapters earlier starts crashed on ([`Startup::track`]).
pub const START_FILE: &str = "graphics-start.json";

/// The most bytes of [`START_FILE`] read, and the most crashed adapters it keeps.
const START_FILE_LIMIT: u64 = 64 * 1024;
const CRASHED_LIMIT: usize = 16;

/// wgpu's variable for choosing an adapter by (part of) its name, any case.
const NAME_ENV: &str = "WGPU_ADAPTER_NAME";

/// Where to read how to choose another adapter, for the error that ends the app.
const HELP: &str =
    "to choose a graphics adapter, see https://github.com/storytold/vectorcraft/blob/main/docs/development.md#desktop-graphics-processor";

/// Frames the UI ran before the failure, below which it was still starting up. The failure in
/// #502 came on the first or second frame; later, the adapter has proved itself, and a lost
/// window is something else (such as the compositor restarting).
pub const STARTUP_FRAMES: u64 = 10;

/// How long the window's first frame may take to reach the screen, from the app's creation,
/// before its adapter counts as hanging ([`watch_first_frame`]). The first frame draws the whole
/// interface and compiles its shaders, a second at most on a slow machine.
pub const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(20);

const AUTOMATIC: PowerPreference = if cfg!(any(windows, target_os = "macos")) { PowerPreference::LowPower } else { PowerPreference::None };

/// Automatic and a missing saved adapter use the display/compositor context.
pub fn uses_display_context(preference: &Preference, env: Option<PowerPreference>) -> bool {
    env.is_none() && matches!(preference, Preference::Auto | Preference::Adapter(_))
}

pub fn preferred_displays(preference: &Preference, env: Option<PowerPreference>) -> Vec<DisplayGpu> {
    if uses_display_context(preference, env) { display_gpus() } else { Vec::new() }
}

pub fn preferred_compositor(preference: &Preference, env: Option<PowerPreference>) -> Option<(u32, u32)> {
    if uses_display_context(preference, env) { crate::compositor_gpu::compositor_gpu() } else { None }
}

/// The adapter name requested for this launch.
pub fn adapter_name_override() -> Option<String> {
    std::env::var(NAME_ENV).ok().filter(|name| !name.is_empty())
}

/// The app's safe backend mask. Shared adapter selection still decides which device draws.
/// Power and name overrides each bypass the backend implied by a saved adapter.
pub fn instance_backends(
    native: Backends,
    windows: bool,
    saved: &Preference,
    debug: (Option<PowerPreference>, Option<&str>),
    backend_override: Option<Backends>,
    listing: ListingRecovery,
    opengl_recovery: impl FnOnce() -> bool,
) -> Backends {
    if let Some(backends) = backend_override {
        return backends;
    }
    match listing {
        ListingRecovery::Dx12 => return Backends::DX12,
        ListingRecovery::OpenGl if windows || native.contains(Backends::GL) => return Backends::GL,
        _ => {}
    }
    if !windows {
        return native;
    }
    let use_saved = debug.0.is_none() && debug.1.is_none_or(str::is_empty);
    let mut backends = Backends::DX12;
    if use_saved && matches!(saved, Preference::Adapter(key) if key.backend == "vulkan") {
        backends |= Backends::VULKAN;
    }
    let saved_gl = use_saved && matches!(saved, Preference::Adapter(key) if key.backend == "gl");
    if saved_gl || opengl_recovery() {
        backends |= Backends::GL;
    }
    backends
}

/// Whether a Windows start lists OpenGL's adapters beside Direct3D 12's: only when it leaves an
/// adapter out (an earlier start crashed on it, or a restart failed on it), when
/// `WGPU_ADAPTER_NAME` names one (it may be an OpenGL adapter), or when DX12 lists no hardware
/// adapter (Windows 7, or a GPU without a DX12 driver, which then draws through OpenGL as before
/// rather than on the CPU with WARP). wgpu's OpenGL backend keeps a hidden window on a thread that
/// pumps no messages, and Windows waits on it when the input language changes, so the whole app
/// hung on a switch to another keyboard layout (#4150, gfx-rs/wgpu#10504), even drawing with DX12.
pub fn windows_opengl(left_out: &LeftOut) -> bool {
    opengl_needed(left_out, !skipped().is_empty(), std::env::var_os(NAME_ENV).is_some(), dx12_lists_hardware)
}

/// [`windows_opengl`], with a restart leaving adapters out (`skipping`) and an adapter named
/// (`named`): `dx12_hardware` is asked only when nothing else decides.
fn opengl_needed(left_out: &LeftOut, skipping: bool, named: bool, dx12_hardware: impl FnOnce() -> bool) -> bool {
    !left_out.adapters.is_empty() || skipping || named || !dx12_hardware()
}

/// Whether Direct3D 12 lists a hardware adapter; WARP, its software one, doesn't count. A driver
/// that crashes here leaves a listing crash for the next start to recover from.
#[cfg(windows)]
fn dx12_lists_hardware() -> bool {
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = Backends::DX12;
    // The shader compiler the window's own instance takes (#1194).
    descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::from_env().unwrap_or(wgpu::Dx12Compiler::Fxc);
    let instance = wgpu::Instance::new(descriptor);
    let kinds: Vec<DeviceType> = pollster::block_on(instance.enumerate_adapters(Backends::DX12)).iter().map(|a| a.get_info().device_type).collect();
    log::info!("Direct3D 12 lists these graphics adapters: {kinds:?}");
    any_hardware(&kinds)
}

#[cfg(not(windows))]
fn dx12_lists_hardware() -> bool {
    false
}

/// Is one of the adapters of these kinds hardware, not software such as WARP?
#[cfg(any(windows, test))]
fn any_hardware(kinds: &[DeviceType]) -> bool {
    kinds.iter().any(|k| *k != DeviceType::Cpu)
}

/// The limits to ask the device for: what eframe `asked` for, lowered to what the `adapter` offers
/// wherever it offers less, so a GPU short of one of them still gets a device (#2105). The texture
/// side, which bounds the window's surface, is the adapter's own, above eframe's 8192 px when the
/// adapter allows more, so a window larger than that keeps its surface (#1459).
pub fn device_limits(asked: wgpu::Limits, adapter: &wgpu::Limits) -> wgpu::Limits {
    let mut limits = asked.or_worse_values_from(adapter);
    limits.max_texture_dimension_2d = adapter.max_texture_dimension_2d;
    limits
}

/// A GPU with a monitor attached, as the system reports it ([`display_gpus`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayGpu {
    /// PCI `(vendor, device)` ids, as wgpu's `AdapterInfo` reports them.
    pub pci: (u32, u32),
    /// Drives the display the user most likely looks at: on Windows the primary display, on Linux
    /// a built-in panel (`eDP`, `LVDS` or `DSI`).
    pub primary: bool,
}

impl std::fmt::Display for DisplayGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04x}:{:04x}{}", self.pci.0, self.pci.1, if self.primary { " (primary)" } else { "" })
    }
}

/// The GPUs that drive a display, each once. Windows enumerates its display devices
/// (`EnumDisplayDevices`: those attached to the desktop, and the primary one); Linux reads the
/// connected connectors in `/sys/class/drm`. macOS and the rest report nothing, so the power
/// preference decides as before; so does a system whose GPUs report no PCI ids.
pub fn display_gpus() -> Vec<DisplayGpu> {
    #[cfg(windows)]
    {
        windows_display_gpus()
    }
    #[cfg(target_os = "linux")]
    {
        linux_display_gpus(std::path::Path::new("/sys/class/drm"))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Vec::new()
    }
}

/// Record that the GPU `pci` drives a display, merging it with its other displays.
#[cfg(any(windows, target_os = "linux", test))]
fn add_display_gpu(gpus: &mut Vec<DisplayGpu>, pci: (u32, u32), primary: bool) {
    match gpus.iter_mut().find(|g| g.pci == pci) {
        Some(gpu) => gpu.primary |= primary,
        None => gpus.push(DisplayGpu { pci, primary }),
    }
}

/// Windows' display devices: one per GPU output; those `ATTACHED_TO_DESKTOP` show a monitor, one
/// of them the `PRIMARY_DEVICE`. The registry doesn't tell a user which adapter drives a display,
/// and WMI reports a resolution for a GPU without a monitor, so this is the way.
#[cfg(windows)]
fn windows_display_gpus() -> Vec<DisplayGpu> {
    use winsafe::co::DISPLAY_DEVICE as Flags;
    let mut gpus = Vec::new();
    // A machine has a handful of display devices; the cap only bounds a runaway enumeration.
    for device in winsafe::EnumDisplayDevices(None, None).take(256) {
        let device = match device {
            Ok(d) => d,
            // The enumeration ends with "no more items" or, from a driver, with any other error.
            Err(e) => {
                log::debug!("display devices: {e}");
                break;
            }
        };
        if !device.StateFlags.has(Flags::ATTACHED_TO_DESKTOP) {
            continue;
        }
        // Remote Desktop and other non-PCI devices (`ROOT\BasicDisplay\0000`) are left out.
        let Some(pci) = pci_ids(&device.DeviceID()) else { continue };
        add_display_gpu(&mut gpus, pci, device.StateFlags.has(Flags::PRIMARY_DEVICE));
    }
    gpus
}

/// The PCI `(vendor, device)` of a Windows device id such as
/// `PCI\VEN_10DE&DEV_2204&SUBSYS_40421458&REV_A1`, any case; `None` for anything else.
#[cfg(any(windows, test))]
fn pci_ids(device_id: &str) -> Option<(u32, u32)> {
    let field = |key: &str| {
        device_id.split(['\\', '&']).find_map(|part| {
            let (name, hex) = part.split_at_checked(key.len())?;
            if name.eq_ignore_ascii_case(key) && hex.bytes().all(|b| b.is_ascii_hexdigit()) { u32::from_str_radix(hex, 16).ok() } else { None }
        })
    };
    Some((field("VEN_")?, field("DEV_")?))
}

/// Linux: every connector `cardN-CONNECTOR` under `drm` whose `status` is `connected`, with the
/// PCI ids of its card (`cardN/device/{vendor,device}`). A built-in panel is the primary display.
#[cfg(any(target_os = "linux", test))]
fn linux_display_gpus(drm: &std::path::Path) -> Vec<DisplayGpu> {
    let read_hex = |p: std::path::PathBuf| -> Option<u32> {
        let s = std::fs::read_to_string(p).ok()?;
        u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
    };
    let mut gpus = Vec::new();
    let Ok(entries) = std::fs::read_dir(drm) else { return gpus };
    // A machine has a handful of connectors; the cap only bounds a pathological sysfs.
    for entry in entries.flatten().take(256) {
        let name = entry.file_name();
        let Some((card, connector)) = name.to_str().and_then(|n| n.split_once('-')) else { continue };
        let connected = std::fs::read_to_string(entry.path().join("status")).is_ok_and(|s| s.trim() == "connected");
        if !connected {
            continue;
        }
        let device = drm.join(card).join("device");
        let (Some(v), Some(d)) = (read_hex(device.join("vendor")), read_hex(device.join("device"))) else { continue };
        add_display_gpu(&mut gpus, (v, d), is_internal_panel(connector));
    }
    gpus
}

/// A laptop's built-in panel: an embedded DisplayPort, LVDS or DSI connector.
#[cfg(any(target_os = "linux", test))]
fn is_internal_panel(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|kind| connector.starts_with(kind))
}

/// Canonical full identity, not `AdapterKey`'s deliberately abbreviated human display label.
#[cfg(test)]
fn key(candidate: &Candidate) -> String {
    adapter_fingerprint(&AdapterKey::of(candidate))
}

/// Fixed-order, domain-separated canonical arrays cover every identity field. Display labels
/// are not identity; only bounded fingerprints and human labels enter the recovery file.
fn fingerprint(value: serde_json::Value) -> String {
    format!("sha256:{:x}", Sha256::digest(value.to_string().as_bytes()))
}

fn adapter_fingerprint(key: &AdapterKey) -> String {
    fingerprint(serde_json::json!(["adapter-v1", key.name, key.backend, key.vendor, key.device, key.pci_bus_id, key.driver]))
}

fn preference_fingerprint(preference: &Preference) -> String {
    fingerprint(match preference {
        Preference::Auto => serde_json::json!(["preference-v1", "auto"]),
        Preference::LowPower => serde_json::json!(["preference-v1", "lowPower"]),
        Preference::Software => serde_json::json!(["preference-v1", "software"]),
        Preference::Adapter(key) => serde_json::json!(["preference-v1", "adapter", adapter_fingerprint(key)]),
    })
}

fn version_fingerprint(version: &str) -> String {
    fingerprint(serde_json::json!(["version-v1", version]))
}

fn is_fingerprint(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

fn recorded_name(name: &str) -> String {
    let name = name.trim();
    let mut end = name.len().min(128);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_string()
}

/// The SDK must see all duplicates before exclusions: removing the corrected adapter must not
/// resurrect its stale sibling. The same policy eligibility is exposed to Preferences.
fn apply_shared_eligibility(candidates: &mut [Candidate]) {
    let mut eligible = vec![false; candidates.len()];
    for index in craft_gpu_device::ranked(candidates, &Preference::Auto) {
        eligible[index] = true;
    }
    for (candidate, eligible) in candidates.iter_mut().zip(eligible) {
        candidate.usable &= eligible;
    }
}

/// The old restart format lacked bus and driver identity. It may exclude an adapter only when
/// exactly one listed candidate has that label; otherwise leave it to the full-key retry.
fn legacy_key(candidate: &Candidate) -> String {
    if candidate.vendor == 0 && candidate.device == 0 {
        format!("{:?}:{}", candidate.backend, candidate.name.replace(',', " ").trim())
    } else {
        format!("{:?}:{:04x}:{:04x}", candidate.backend, candidate.vendor, candidate.device)
    }
}

fn excluded(candidates: &[Candidate], index: usize, skip: &[String]) -> bool {
    if skip.is_empty() {
        return false;
    }
    let Some(candidate) = candidates.get(index) else { return true };
    let actual = AdapterKey::of(candidate);
    let fingerprint = adapter_fingerprint(&actual);
    skip.iter().any(|token| {
        if is_fingerprint(token) {
            *token == fingerprint
        } else if let Ok(saved) = serde_json::from_str::<AdapterKey>(token) {
            // Crash identity is exact, unlike the SDK's tolerant saved-choice matching.
            saved == actual
        } else {
            *token == legacy_key(candidate) && candidates.iter().filter(|c| legacy_key(c) == *token).count() == 1
        }
    })
}

fn drives(candidate: &Candidate, displays: &[DisplayGpu]) -> (bool, bool) {
    let shown = displays.iter().find(|g| g.pci != (0, 0) && g.pci == (candidate.vendor, candidate.device));
    (shown.is_some(), shown.is_some_and(|g| g.primary))
}

fn composites(candidate: &Candidate, compositor: Option<(u32, u32)>) -> bool {
    (candidate.vendor != 0 || candidate.device != 0) && compositor == Some((candidate.vendor, candidate.device))
}

/// Prefer the GPU the compositor or display uses. Without that context, retain the
/// platform default from before saved preferences were introduced.
fn automatic_preference(candidates: &[Candidate], displays: &[DisplayGpu], compositor: Option<(u32, u32)>, power: PowerPreference) -> Preference {
    let context = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.usable && !c.is_software() && c.backend != Backend::Gl && (composites(c, compositor) || drives(c, displays).0))
        .max_by_key(|(i, c)| (composites(c, compositor), drives(c, displays).1, std::cmp::Reverse(*i)));
    if let Some((_, candidate)) = context {
        return Preference::Adapter(AdapterKey::of(candidate));
    }
    if power == PowerPreference::LowPower {
        return Preference::LowPower;
    }

    // Keep the native enumeration order among usable hardware, with OpenGL and software as fallbacks.
    candidates
        .iter()
        .filter(|c| c.usable)
        .min_by_key(|c| (c.is_software(), c.backend == Backend::Gl))
        .map_or(Preference::Auto, |c| Preference::Adapter(AdapterKey::of(c)))
}

/// Startup feedback from the preference and adapter actually used on this attempt.
#[derive(Clone, Default)]
pub struct SelectionStatus {
    pub saved_preference: bool,
    pub notices: Vec<Notice>,
}

fn effective_preference(
    candidates: &[Candidate],
    saved: &Preference,
    env_power: Option<PowerPreference>,
    displays: &[DisplayGpu],
    compositor: Option<(u32, u32)>,
    named: Option<&str>,
) -> (Preference, SelectionStatus) {
    if let Some(name) = named.map(str::to_lowercase).filter(|n| !n.is_empty())
        && let Some(candidate) = candidates.iter().find(|c| c.usable && c.name.to_lowercase().contains(&name))
    {
        return (Preference::Adapter(AdapterKey::of(candidate)), SelectionStatus::default());
    }
    if let Some(power) = env_power {
        let preference = if power == PowerPreference::LowPower { Preference::LowPower } else { Preference::Auto };
        return (preference, SelectionStatus::default());
    }
    let mut status = SelectionStatus { saved_preference: !matches!(saved, Preference::Auto), ..Default::default() };
    match saved {
        Preference::Auto => {}
        Preference::Adapter(key) if !candidates.iter().any(|c| c.usable && key.matches(c)) => {
            status.notices.push(Notice::AdapterMissing(key.clone()));
        }
        _ => return (saved.clone(), status),
    }
    (automatic_preference(candidates, displays, compositor, AUTOMATIC), status)
}

struct StartupSelection {
    index: usize,
    key: AdapterKey,
    preference: Preference,
    status: SelectionStatus,
    retried: bool,
}

/// Select with the shared policy from the already qualified inventory. The index stays in the
/// original enumeration. Retry earlier crashes only if no other adapter can draw, keeping the
/// current restart's exclusions in both attempts.
fn select_startup_adapter(
    candidates: &[Candidate],
    saved: &Preference,
    debug: (Option<PowerPreference>, Option<&str>),
    displays: &[DisplayGpu],
    compositor: Option<(u32, u32)>,
    skip: &[String],
    crashed: &[String],
) -> Option<StartupSelection> {
    let mut available = candidates.to_vec();
    let mut select = |earlier_crashes: &[String], retried| {
        for (index, candidate) in available.iter_mut().enumerate() {
            candidate.usable = candidates[index].usable && !excluded(candidates, index, skip) && !excluded(candidates, index, earlier_crashes);
        }
        let (preference, mut status) = effective_preference(&available, saved, debug.0, displays, compositor, debug.1);
        if let Preference::Adapter(key) = &preference
            && available.iter().any(|c| c.usable && AdapterKey::of(c) == *key)
        {
            // Shared driver eligibility has already been applied. Keep an exact eligible key
            // ahead of tolerant matches, without asking the SDK to select a second time.
            for candidate in &mut available {
                candidate.usable &= AdapterKey::of(candidate) == *key;
            }
        }
        let selection = craft_gpu_device::select(&available, &preference)?;
        let chosen = available.get(selection.index)?;
        // Only effective_preference can report a missing saved choice. A temporary key for
        // the display, compositor or a debug override is never a saved preference.
        status.notices.extend(selection.notices.into_iter().filter(|notice| !matches!(notice, Notice::AdapterMissing(_))));
        Some(StartupSelection { index: selection.index, key: AdapterKey::of(chosen), preference, status, retried })
    };
    let selected = select(crashed, false);
    if selected.is_some() || crashed.is_empty() { selected } else { select(&[], true) }
}

/// The adapters [`SKIP_ENV`] lists.
pub fn skipped() -> Vec<String> {
    std::env::var(SKIP_ENV).map(|v| parse_skip(&v)).unwrap_or_default()
}

fn parse_skip(v: &str) -> Vec<String> {
    if v.trim_start().starts_with('[') {
        let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(v) else { return Vec::new() };
        return values
            .into_iter()
            .filter_map(|v| {
                if let Some(old) = v.as_str() {
                    return Some(old.to_string());
                }
                serde_json::from_value::<AdapterKey>(v).ok().map(|key| adapter_fingerprint(&key))
            })
            .collect();
    }
    v.split(',').map(str::trim).filter(|k| !k.is_empty()).map(String::from).collect()
}

fn encode_skip(skip: &[String]) -> String {
    let values: Vec<serde_json::Value> = skip
        .iter()
        .map(|token| serde_json::from_str::<AdapterKey>(token).map_or_else(|_| serde_json::json!(token), |key| serde_json::json!(key)))
        .collect();
    serde_json::Value::Array(values).to_string()
}

/// Whether `WGPU_BACKEND` or `WGPU_ADAPTER_NAME` is set: then a start uses the backends and the
/// adapter they name, and leaves out none that earlier starts crashed on.
pub fn explicit_choice() -> bool {
    std::env::var_os("WGPU_BACKEND").is_some() || std::env::var_os(NAME_ENV).is_some()
}

/// How the last start ended when it ended before the window's first frame reached the screen,
/// with no error or panic to report: a crash in the graphics driver (#2243), or the process was
/// ended from outside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Crash {
    /// While the adapters were being listed, before one was picked.
    Listing,
    /// On the adapter with this full-key fingerprint and bounded name.
    Adapter { key: String, name: String },
}

/// Which backends to list after a crash that occurred before an adapter was picked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListingRecovery {
    #[default]
    Normal,
    Dx12,
    OpenGl,
}

/// What a start leaves out because earlier starts crashed ([`Startup::track`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    /// Fingerprints of the complete adapter keys that crashed a start.
    pub adapters: Vec<String>,
    pub listing: ListingRecovery,
    /// The crash the last start ended in, when this start leaves something out for it.
    pub crash: Option<Crash>,
}

/// An adapter in [`START_FILE`]: its full-key fingerprint and bounded human name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Recorded {
    key: String,
    name: String,
}

/// The start in progress, in [`START_FILE`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Starting {
    /// The adapter picked; `None` while the adapters are being listed.
    adapter: Option<Recorded>,
    /// The listing found an adapter of a backend other than OpenGL.
    native: bool,
    /// This start is trying Direct3D 12 alone after a saved backend listing crashed.
    recovering_dx12: bool,
}

/// What [`START_FILE`] holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct StartRecord {
    /// Fingerprints of the app version and complete preference: crashes count only for the same choice.
    version: String,
    preference: String,
    /// The start in progress, from before the graphics start until its first frame reaches the
    /// screen or the app ends without crashing.
    starting: Option<Starting>,
    /// The adapters that crashed a start, oldest first.
    crashed: Vec<Recorded>,
    /// A start crashed while listing the adapters.
    listing_crashed: bool,
    /// Isolated Direct3D 12 recovery crashed or found no adapter that could draw.
    dx12_unavailable: bool,
}

impl StartRecord {
    /// This start's record, made from the one the last start left (`previous`; `None` when there
    /// is none or it can't be read), and the crash that start ended in, if it did. A record
    /// written by another version or under another complete `preference` is dropped.
    fn begin(previous: Option<Self>, version: &str, preference: &Preference) -> (Self, Option<Crash>) {
        let version = version_fingerprint(version);
        let preference = preference_fingerprint(preference);
        let mut record = previous.filter(|r| r.version == version && r.preference == preference).unwrap_or_default();
        let previous_start = record.starting.take();
        let recovering_dx12 = previous_start.as_ref().is_some_and(|s| s.recovering_dx12);
        let crash = previous_start.map(|s| match s.adapter {
            Some(Recorded { key, name }) => Crash::Adapter { key, name },
            None => Crash::Listing,
        });
        match &crash {
            Some(Crash::Adapter { key, name }) if !record.crashed.iter().any(|c| &c.key == key) => {
                record.crashed.push(Recorded { key: key.clone(), name: name.clone() });
                if record.crashed.len() > CRASHED_LIMIT {
                    record.crashed.remove(0);
                }
            }
            Some(Crash::Listing) => {
                record.listing_crashed = true;
                record.dx12_unavailable |= recovering_dx12;
            }
            _ => {}
        }
        record.version = version;
        record.preference = preference;
        record.starting = Some(Starting::default());
        (record, crash)
    }

    fn listing_recovery(&self, preference: &Preference, windows: bool) -> ListingRecovery {
        if !self.listing_crashed {
            return ListingRecovery::Normal;
        }
        let saved_backend = matches!(preference, Preference::Adapter(key) if matches!(key.backend.as_str(), "vulkan" | "gl"));
        if windows && saved_backend && !self.dx12_unavailable { ListingRecovery::Dx12 } else { ListingRecovery::OpenGl }
    }

    /// What this start leaves out. The explicit backend or adapter environment override wins.
    fn left_out(&self, crash: Option<Crash>, preference: &Preference, explicit: bool) -> LeftOut {
        if explicit {
            return LeftOut::default();
        }
        let listing = if cfg!(target_os = "macos") { ListingRecovery::Normal } else { self.listing_recovery(preference, cfg!(windows)) };
        let crash = crash.filter(|c| matches!(c, Crash::Adapter { .. }) || listing != ListingRecovery::Normal);
        LeftOut { adapters: self.crashed.iter().map(|c| c.key.clone()).collect(), listing, crash }
    }

    /// The adapter picked, and whether the listing found a backend other than OpenGL.
    fn picked(&mut self, key: &AdapterKey, name: &str, native: bool) {
        if let Some(starting) = &mut self.starting {
            starting.adapter = Some(Recorded { key: adapter_fingerprint(key), name: recorded_name(name) });
            starting.native = native;
        }
    }

    /// The listing found no adapter that can show the window: nothing is left to leave out, so the
    /// crashes are forgotten and the next start tries every adapter again.
    fn none_left(&mut self) {
        self.crashed.clear();
        self.listing_crashed = false;
        self.dx12_unavailable = false;
    }

    /// The window's first frame reached the screen: the adapter it was drawn on, and the listing
    /// when it found an adapter of a backend other than OpenGL, no longer count as crashed.
    fn presented(&mut self) {
        let Some(starting) = self.starting.take() else { return };
        if let Some(adapter) = starting.adapter {
            self.crashed.retain(|c| c.key != adapter.key);
        }
        if starting.native && !starting.recovering_dx12 {
            self.listing_crashed = false;
            self.dx12_unavailable = false;
        }
    }

    /// The start ended without crashing: a normal exit, an error, or a restart on another adapter.
    fn ended(&mut self) {
        self.starting = None;
    }

    fn to_json(&self) -> String {
        let recorded = |r: &Recorded| serde_json::json!({ "key": r.key, "name": r.name });
        let mut v = serde_json::json!({
            "schema": 3,
            "version": self.version,
            "gpuPreference": self.preference,
            "crashed": self.crashed.iter().map(recorded).collect::<Vec<_>>(),
            "listingCrashed": self.listing_crashed,
            "dx12Unavailable": self.dx12_unavailable,
        });
        if let (Some(s), Some(map)) = (&self.starting, v.as_object_mut()) {
            map.insert(
                "starting".into(),
                serde_json::json!({ "adapter": s.adapter.as_ref().map(recorded), "native": s.native, "recoveringDx12": s.recovering_dx12 }),
            );
        }
        v.to_string()
    }

    /// The record in `text`; `None` when it isn't one.
    fn parse(text: &str) -> Option<Self> {
        if text.len() > START_FILE_LIMIT as usize {
            return None;
        }
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let schema = v.get("schema")?.as_u64()?;
        // Schema 2 had complete keys, so its bounded records can be migrated exactly. Older
        // lossy labels cannot distinguish buses/drivers and are deliberately reset.
        if schema != 2 && schema != 3 {
            return None;
        }
        let identity = |v: &serde_json::Value| -> Option<String> {
            let value = v.as_str()?;
            is_fingerprint(value).then(|| value.to_string())
        };
        let recorded = |v: &serde_json::Value| -> Option<Recorded> {
            let key = if schema == 2 {
                adapter_fingerprint(&serde_json::from_value::<AdapterKey>(v.get("key")?.clone()).ok()?)
            } else {
                identity(v.get("key")?)?
            };
            Some(Recorded { key, name: recorded_name(v.get("name")?.as_str()?) })
        };
        let starting = match v.get("starting") {
            None => None,
            Some(s) => Some(Starting {
                adapter: match s.get("adapter") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(a) => Some(recorded(a)?),
                },
                native: s.get("native")?.as_bool()?,
                recovering_dx12: s.get("recoveringDx12").map_or(Some(false), serde_json::Value::as_bool)?,
            }),
        };
        let crashed = v.get("crashed")?.as_array()?;
        Some(Self {
            version: if schema == 2 { version_fingerprint(v.get("version")?.as_str()?) } else { identity(v.get("version")?)? },
            preference: if schema == 2 {
                preference_fingerprint(&serde_json::from_value::<Preference>(v.get("gpuPreference")?.clone()).ok()?)
            } else {
                identity(v.get("gpuPreference")?)?
            },
            starting,
            crashed: crashed.iter().take(CRASHED_LIMIT).map(recorded).collect::<Option<_>>()?,
            listing_crashed: v.get("listingCrashed")?.as_bool()?,
            dx12_unavailable: v.get("dx12Unavailable").map_or(Some(false), serde_json::Value::as_bool)?,
        })
    }
}

/// [`START_FILE`], open and locked while the start runs, so that a second copy of the app starting
/// at the same time doesn't take it for the record of a start that crashed.
struct StartFile {
    file: std::fs::File,
    record: StartRecord,
}

impl Drop for StartFile {
    /// Frees the lock when the start releases the file. A child process that any thread starts holds
    /// a copy of the file's handle until it runs its program, and the lock is only freed by closing
    /// every copy or by unlocking.
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

impl StartFile {
    /// Open `dir`'s [`START_FILE`], with the record the last start left in it (`None` when there is
    /// none or it can't be read). `Ok(None)` when another copy of the app holds it.
    fn open(dir: &Path) -> std::io::Result<Option<(std::fs::File, Option<StartRecord>)>> {
        std::fs::create_dir_all(dir)?;
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join(START_FILE))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        let mut text = String::new();
        // Text that isn't UTF-8, or is longer than any record, is ignored like a damaged record.
        let previous = (&file).take(START_FILE_LIMIT).read_to_string(&mut text).ok().and_then(|_| StartRecord::parse(&text));
        Ok(Some((file, previous)))
    }

    fn write(&mut self) {
        let text = self.record.to_json();
        let written = self.file.set_len(0).and_then(|()| self.file.rewind()).and_then(|()| self.file.write_all(text.as_bytes()));
        if let Err(e) = written {
            log::warn!("{START_FILE}: {e}");
        }
    }
}

/// What the window's start-up leaves for [`finish`].
#[derive(Default)]
pub struct Startup {
    /// The key of the adapter [`selector`] picked.
    adapter: OnceLock<String>,
    /// The UI's context, which counts the frames run.
    ui: OnceLock<egui::Context>,
    /// When the app was created, the files named at the start opened: the first frame is due.
    ready: OnceLock<Instant>,
    /// [`START_FILE`] while the start runs ([`Self::track`]).
    start: Mutex<Option<StartFile>>,
    recovering_dx12: AtomicBool,
    /// Feedback for the UI after eframe has picked its adapter.
    selection_status: Mutex<SelectionStatus>,
}

impl Startup {
    /// The app was created on `ctx`.
    pub fn created(&self, ctx: &egui::Context) {
        // Set once; the window is created once.
        let _ = self.ui.set(ctx.clone());
    }

    /// The app is ready to draw its first frame.
    pub fn ready(&self) {
        // Set once, like `created`.
        let _ = self.ready.set(Instant::now());
    }

    /// Record this start in `dir`'s [`START_FILE`] until the window's first frame reaches the
    /// screen or the app ends without crashing, and say what it leaves out for the starts that
    /// crashed before (see the module docs). `preference` is Preferences › Performance › Graphics
    /// Processor as a shared preference; `explicit` is [`explicit_choice`]. When the file can't be used (it can't be
    /// written, or another copy of the app is starting), nothing is recorded or left out.
    pub fn track(&self, dir: &Path, preference: &Preference, explicit: bool) -> LeftOut {
        let (file, previous) = match StartFile::open(dir) {
            Ok(Some(opened)) => opened,
            Ok(None) => {
                log::info!("{START_FILE}: another VectorCraft is starting, so this start isn't recorded");
                return LeftOut::default();
            }
            Err(e) => {
                log::warn!("{START_FILE}: {e}");
                return LeftOut::default();
            }
        };
        let (mut record, crash) = StartRecord::begin(previous, vectorcraft_ui_egui::os_window::version(), preference);
        let left_out = record.left_out(crash.clone(), preference, explicit);
        let recovering_dx12 = left_out.listing == ListingRecovery::Dx12;
        if let Some(starting) = &mut record.starting {
            starting.recovering_dx12 = recovering_dx12;
        }
        self.recovering_dx12.store(recovering_dx12, Ordering::Relaxed);
        match &crash {
            Some(Crash::Adapter { key, name }) => {
                log::warn!("the last start ended on graphics adapter {name} ({key}) before the window's first frame reached the screen")
            }
            Some(Crash::Listing) => log::warn!("the last start ended while it listed the graphics adapters"),
            None => {}
        }
        if explicit && (!record.crashed.is_empty() || record.listing_crashed) {
            log::info!("WGPU_BACKEND or WGPU_ADAPTER_NAME is set: no adapter is left out for the starts that crashed");
        }
        if !left_out.adapters.is_empty() {
            log::warn!("leaving out the graphics adapters earlier starts crashed on: {}", left_out.adapters.join(", "));
        }
        match left_out.listing {
            ListingRecovery::Dx12 => log::warn!("a saved graphics backend crashed during listing: trying Direct3D 12 alone"),
            ListingRecovery::OpenGl => log::warn!("an earlier graphics listing failed: trying OpenGL alone"),
            ListingRecovery::Normal => {}
        }
        let mut file = StartFile { file, record };
        file.write();
        *self.start.lock().unwrap_or_else(PoisonError::into_inner) = Some(file);
        left_out
    }

    /// The saved-choice hint and notices from the adapter actually selected.
    pub fn selection_status(&self) -> SelectionStatus {
        self.selection_status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// [`selector`] picked the adapter with this full key and name; `native` when the listing found
    /// an adapter of a backend other than OpenGL.
    fn picked(&self, key: &AdapterKey, name: &str, native: bool) {
        // Set once; eframe picks the adapter once.
        let _ = self.adapter.set(adapter_fingerprint(key));
        self.update(|r| r.picked(key, name, native), false);
    }

    /// [`selector`] found no adapter that can show the window.
    fn none_left(&self) {
        if !self.recovering_dx12.load(Ordering::Relaxed) {
            self.update(StartRecord::none_left, false);
        }
    }

    /// The window's first frame reached the screen, or the window started minimized.
    fn presented(&self) {
        #[cfg(target_os = "macos")]
        super::open_documents::presented();
        self.update(StartRecord::presented, true);
    }

    /// The app ends, or starts again, without crashing.
    fn ended(&self) {
        self.update(StartRecord::ended, true);
    }

    /// Change the record and write it; `last` releases the file for the next start.
    fn update(&self, change: impl FnOnce(&mut StartRecord), last: bool) {
        let mut start = self.start.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = start.as_mut() {
            change(&mut file.record);
            file.write();
        }
        if last {
            *start = None;
        }
    }
}

/// What [`watch_first_frame`] makes of the window's start.
#[derive(Debug, PartialEq, Eq)]
enum FirstFrame {
    /// Not due yet.
    Wait,
    /// On the screen (the second frame began, so the first was presented), or the window was
    /// minimized at the start: nothing to watch.
    Shown,
    /// Overdue.
    Hung,
    /// Overdue, but the UI is still building the first frame: the app's own work (on a slow
    /// machine, or with antivirus reading every font file), not the adapter, which has been given
    /// nothing to show yet.
    Busy,
}

/// The window's start after `frames` frames run, `since` its first frame was due and
/// `since_built` the first frame's UI pass ended (`None` while it runs). A frame counts once its
/// UI pass ends, before it is painted, so the adapter's time starts there: with no frame run, the
/// UI thread is in the app's code, and starting again without the adapter wouldn't help (#5160).
fn first_frame(frames: u64, since: Duration, since_built: Option<Duration>, minimized: bool) -> FirstFrame {
    if frames >= 2 || minimized {
        FirstFrame::Shown
    } else if frames == 0 {
        if since >= FIRST_FRAME_TIMEOUT { FirstFrame::Busy } else { FirstFrame::Wait }
    } else if since_built.unwrap_or(since) >= FIRST_FRAME_TIMEOUT {
        FirstFrame::Hung
    } else {
        FirstFrame::Wait
    }
}

/// Watch the window's first frame from another thread: once it reaches the screen, clear the start
/// from [`START_FILE`]; when it hasn't reached the screen [`FIRST_FRAME_TIMEOUT`] after its UI pass
/// ended, start the app again without the adapter, as [`finish`] does for one that failed, and end
/// this process, whose UI thread is stuck in the graphics driver. A first frame still being built
/// that long is waited for, with a note in the log.
pub fn watch_first_frame(startup: Arc<Startup>) {
    let mut built: Option<Instant> = None;
    let mut noted = false;
    let watch = move || loop {
        std::thread::sleep(Duration::from_millis(250));
        let Some(due) = startup.ready.get() else { continue };
        let ui = startup.ui.get();
        let frames = ui.map_or(0, egui::Context::cumulative_frame_nr);
        if frames >= 1 && built.is_none() {
            built = Some(Instant::now());
        }
        let minimized = ui.and_then(|c| c.input(|i| i.viewport().minimized)).unwrap_or(false);
        match first_frame(frames, due.elapsed(), built.map(|t| t.elapsed()), minimized) {
            FirstFrame::Wait => continue,
            FirstFrame::Busy => {
                if !noted {
                    log::warn!(
                        "the window's first frame is still being built after {}s: waiting for it (the app's work, not the graphics adapter)",
                        FIRST_FRAME_TIMEOUT.as_secs()
                    );
                    noted = true;
                }
                continue;
            }
            FirstFrame::Shown => {
                startup.presented();
                return;
            }
            FirstFrame::Hung => {}
        }
        let mut skip = skipped();
        let Some(failed) = restart_without(true, frames, startup.adapter.get().map(String::as_str), &skip) else { return };
        log::error!(
            "the window's first frame didn't reach the screen in {}s on graphics adapter {failed}: starting again without it",
            FIRST_FRAME_TIMEOUT.as_secs()
        );
        // The new app records its own start.
        startup.ended();
        skip.push(failed.to_string());
        match restart(&encode_skip(&skip), false) {
            Ok(()) => std::process::exit(0),
            Err(e) => {
                log::error!("starting again failed: {e}");
                return;
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("first frame".into()).spawn(watch) {
        log::warn!("no watch on the window's first frame: {e}");
    }
}

/// eframe's selector, using the shared policy after app-specific presentation exclusions.
/// `inventory` retains actual keys and surface/shared-policy eligibility for Preferences; notices are retained on Startup.
pub fn selector(
    preference: Preference,
    debug: (Option<PowerPreference>, Option<String>),
    displays: Vec<DisplayGpu>,
    compositor: Option<(u32, u32)>,
    crashed: Vec<String>,
    startup: Arc<Startup>,
    inventory: Arc<Mutex<Vec<Candidate>>>,
) -> NativeAdapterSelectorMethod {
    let skip = skipped();
    Arc::new(move |adapters, surface| {
        let mut candidates: Vec<Candidate> = adapters.iter().map(|a| Candidate::of(a, surface)).collect();
        if startup.recovering_dx12.load(Ordering::Relaxed) {
            // WARP does not qualify as native recovery while OpenGL is still available to try.
            for candidate in &mut candidates {
                candidate.usable &= !candidate.is_software();
            }
        }
        apply_shared_eligibility(&mut candidates);
        let selection = select_startup_adapter(&candidates, &preference, (debug.0, debug.1.as_deref()), &displays, compositor, &skip, &crashed);
        let native = candidates.iter().any(|c| c.backend != Backend::Gl);
        for candidate in &candidates {
            log::info!("graphics adapter: {candidate}");
        }
        *inventory.lock().unwrap_or_else(PoisonError::into_inner) = candidates;
        let Some(selection) = selection else {
            startup.none_left();
            return Err(craft_gpu_device::OpenError::NoAdapter.to_string());
        };
        let Some(adapter) = adapters.get(selection.index).cloned() else {
            startup.none_left();
            return Err("the shared graphics selection is not in the enumerated adapters".to_string());
        };
        if selection.retried {
            log::warn!("every usable graphics adapter crashed an earlier start: trying those again, keeping this restart's exclusions");
        }
        for notice in &selection.status.notices {
            log::warn!("{notice}");
        }
        log::info!("drawing on {}; saved preference {preference:?}, effective preference {:?}", selection.key, selection.preference);
        startup.picked(&selection.key, &selection.key.name, native);
        *startup.selection_status.lock().unwrap_or_else(PoisonError::into_inner) = selection.status;
        Ok(adapter)
    })
}

/// The last panic came from the graphics stack (see [`watch_panics`]).
static GRAPHICS_PANIC: AtomicBool = AtomicBool::new(false);

/// Note whether each panic comes from the graphics stack, so [`finish`] can tell a failing adapter
/// from a bug. The hook installed before it (`logging::install`) still logs it.
pub fn watch_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        GRAPHICS_PANIC.store(info.location().is_some_and(|l| in_graphics_stack(l.file())), Ordering::Relaxed);
        default(info);
    }));
}

/// A source file of wgpu (`wgpu-core-30.0.1/src/…`, `wgpu-hal-…`), egui-wgpu or naga, or of the
/// OpenGL renderer macOS falls back to: egui_glow, glutin, glow and eframe's
/// `glow_integration.rs`. egui-wgpu and egui_glow come from the egui fork's git checkout
/// (`…/crates/egui-wgpu/src/…`), whose folders carry no version.
fn in_graphics_stack(file: &str) -> bool {
    file.split(['/', '\\']).any(|dir| {
        ["egui-wgpu", "egui_glow", "glow_integration.rs"].contains(&dir)
            || ["wgpu-", "egui-wgpu-", "naga-", "glutin-", "glutin_", "glow-"].iter().any(|p| dir.starts_with(p))
    })
}

/// The adapter to start again without: the one picked, when the graphics failed while the window
/// was starting up and it wasn't already left out.
fn restart_without<'a>(graphics_failed: bool, frames: u64, picked: Option<&'a str>, skip: &[String]) -> Option<&'a str> {
    picked.filter(|p| graphics_failed && frames < STARTUP_FRAMES && !skip.iter().any(|s| s == p))
}

/// Whether a start whose window no graphics adapter could show may start again on the
/// [`FALLBACK`] renderer: Mesa's software renderer, which draws OpenGL on the CPU (llvmpipe), on
/// Linux and the BSDs, and eframe's OpenGL renderer on macOS (#11042).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Software {
    /// Linux, the BSDs and macOS, and this start isn't on the fallback renderer yet.
    Possible,
    /// This start already draws on it: the app started again with [`SOFTWARE_ENV`], or the user
    /// set `LIBGL_ALWAYS_SOFTWARE` (Linux and the BSDs).
    Tried,
    /// Windows, or a start that `WGPU_BACKEND` or `WGPU_ADAPTER_NAME` chooses.
    Unavailable,
}

impl Software {
    /// This start's [`Software`], from the platform and the environment.
    pub fn from_env() -> Self {
        let libgl_software = !cfg!(target_os = "macos") && std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some();
        Self::decide(cfg!(windows), explicit_choice(), software_start() || libgl_software)
    }

    /// [`from_env`](Self::from_env), on Windows when `windows`, with `WGPU_BACKEND` or
    /// `WGPU_ADAPTER_NAME` set when `explicit`, and already on the fallback renderer when `tried`.
    fn decide(windows: bool, explicit: bool, tried: bool) -> Self {
        if windows || explicit {
            Software::Unavailable
        } else if tried {
            Software::Tried
        } else {
            Software::Possible
        }
    }
}

/// The renderer a start makes when no graphics adapter could show the window, in messages.
pub const FALLBACK: &str = if cfg!(target_os = "macos") { "the OpenGL renderer" } else { "Mesa's software renderer" };

/// Set by the app when it starts again on the [`FALLBACK`] renderer because no graphics adapter
/// could show the window (#2654, #11042).
pub const SOFTWARE_ENV: &str = "VECTORCRAFT_GPU_SOFTWARE";

/// Whether this start is the one the app made on the [`FALLBACK`] renderer ([`SOFTWARE_ENV`]).
pub fn software_start() -> bool {
    std::env::var_os(SOFTWARE_ENV).is_some()
}

/// The [`renderer`] this start draws the window with: the [`FALLBACK`] renderer on a start the
/// app made on it ([`software_start`]), unless `WGPU_BACKEND` or `WGPU_ADAPTER_NAME` names the
/// graphics ([`explicit_choice`]).
pub fn start_renderer() -> eframe::Renderer {
    renderer(uses_fallback(software_start(), explicit_choice()))
}

/// Whether a start draws with the [`FALLBACK`] renderer: one the app made on it (`software`)
/// with no graphics named in the environment (`explicit`).
fn uses_fallback(software: bool, explicit: bool) -> bool {
    software && !explicit
}

/// The environment of a start on the [`FALLBACK`] renderer: [`SOFTWARE_ENV`], and on Linux and
/// the BSDs `LIBGL_ALWAYS_SOFTWARE`, which puts Mesa's OpenGL on llvmpipe.
fn fallback_env() -> &'static [(&'static str, &'static str)] {
    if cfg!(target_os = "macos") { &[(SOFTWARE_ENV, "1")] } else { &[("LIBGL_ALWAYS_SOFTWARE", "1"), (SOFTWARE_ENV, "1")] }
}

/// The renderer eframe draws the window with: wgpu, and on macOS eframe's OpenGL renderer for a
/// start on the [`FALLBACK`] renderer (`fallback`), since Metal listed no adapter that could show
/// the window. Elsewhere Mesa's software renderer draws through wgpu's OpenGL backend.
#[cfg(target_os = "macos")]
pub fn renderer(fallback: bool) -> eframe::Renderer {
    if fallback { eframe::Renderer::Glow } else { eframe::Renderer::Wgpu }
}

#[cfg(not(target_os = "macos"))]
pub fn renderer(_fallback: bool) -> eframe::Renderer {
    eframe::Renderer::Wgpu
}

/// Whether eframe's error comes from the graphics: wgpu, or on macOS the OpenGL renderer.
fn graphics_error(e: &eframe::Error) -> bool {
    match e {
        eframe::Error::Wgpu(_) => true,
        #[cfg(target_os = "macos")]
        eframe::Error::Glutin(_) | eframe::Error::NoGlutinConfigs(..) | eframe::Error::OpenGL(_) => true,
        _ => false,
    }
}

/// The graphics APIs the window can draw with on this platform, for the error that ends the app
/// when no adapter can show it and for the note of a start on the [`FALLBACK`] renderer.
pub const NEEDS: &str = if cfg!(windows) {
    "Direct3D 12, OpenGL 3.3 or OpenGL ES 3.0"
} else if cfg!(target_os = "macos") {
    "Metal or OpenGL"
} else {
    "Vulkan, OpenGL 3.3 or OpenGL ES 3.0"
};

/// What follows the window's run ([`next`]).
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// The window closed normally.
    Done,
    /// Start again without the adapters in `skip`, on the [`FALLBACK`] renderer when `software`.
    Restart { skip: Vec<String>, software: bool },
    /// End the app with this error.
    Stop(String),
}

/// What follows the window's run: `why` it failed (`None` when it closed normally), whether the
/// graphics failed, the `frames` the UI ran, the adapter `picked`, those left out (`skip`) and
/// whether the [`FALLBACK`] renderer is still to try. A failure on an adapter while starting up
/// starts again without it. When no adapter was picked, because none can show the window or no
/// graphics backend started at all (an old GPU whose driver offers neither Vulkan nor OpenGL 3.3 or
/// OpenGL ES 3.0, such as Intel's Ironlake graphics, #2654, or a Mac GPU without Metal support,
/// #11042), the app starts once more on the fallback renderer, and after that the error says what
/// the window needs.
fn next(why: Option<String>, graphics_failed: bool, frames: u64, picked: Option<&str>, mut skip: Vec<String>, software: Software) -> Next {
    let Some(why) = why else { return Next::Done };
    if let Some(failed) = restart_without(graphics_failed, frames, picked, &skip) {
        log::error!("the window failed on graphics adapter {failed} ({why}): starting again without it");
        skip.push(failed.to_string());
        return Next::Restart { skip, software: false };
    }
    if !graphics_failed {
        return Next::Stop(why);
    }
    if picked.is_some() || frames >= STARTUP_FRAMES {
        return Next::Stop(format!("{why} ({HELP})"));
    }
    match software {
        Software::Possible => {
            log::error!("no graphics adapter could show the window ({why}): starting again on {FALLBACK}");
            Next::Restart { skip, software: true }
        }
        Software::Tried => {
            Next::Stop(format!("{why}: no graphics adapter could show the window, not even {FALLBACK} (the graphics driver needs {NEEDS}; {HELP})"))
        }
        Software::Unavailable => Next::Stop(format!("{why}: no graphics adapter could show the window (the graphics driver needs {NEEDS}; {HELP})")),
    }
}

/// After the window's run: `Ok` when it closed normally or the app started again (see the module
/// docs), otherwise why it failed. `outcome` is eframe's result, or the message of a panic that
/// ended it.
pub fn finish(outcome: Result<eframe::Result, String>, startup: &Startup) -> Result<(), String> {
    let (why, graphics_failed) = match outcome {
        Ok(Ok(())) => (None, false),
        Ok(Err(e)) => (Some(e.to_string()), graphics_error(&e)),
        Err(panic) => (Some(panic), GRAPHICS_PANIC.load(Ordering::Relaxed)),
    };
    let frames = startup.ui.get().map_or(0, egui::Context::cumulative_frame_nr);
    let picked = startup.adapter.get().map(String::as_str);
    let try_opengl = graphics_failed && picked.is_none() && frames < STARTUP_FRAMES && startup.recovering_dx12.load(Ordering::Relaxed);
    if try_opengl {
        startup.update(|record| record.dx12_unavailable = true, false);
    }
    // End this start and release the file lock before a replacement process reads it.
    startup.ended();
    if try_opengl {
        let why = why.unwrap_or_default();
        log::error!("Direct3D 12 could not show the window during recovery ({why}): starting again on OpenGL");
        return restart(&encode_skip(&skipped()), false).map_err(|e| format!("{why}; starting again failed: {e}"));
    }
    match next(why.clone(), graphics_failed, frames, picked, skipped(), Software::from_env()) {
        Next::Done => Ok(()),
        Next::Stop(e) => Err(e),
        Next::Restart { skip, software } => {
            let why = why.unwrap_or_default();
            restart(&encode_skip(&skip), software).map_err(|e| format!("{why}; starting again failed: {e}"))
        }
    }
}

/// Start the app again with the same arguments, leaving out the adapters in `skip`, and on the
/// [`FALLBACK`] renderer when `software` ([`fallback_env`], with [`SOFTWARE_ENV`] so it is tried
/// once). On Unix the new app replaces this process (same process id, so an AppImage keeps
/// its files mounted), and this returns only on failure; on Windows it starts beside this one,
/// which then exits. On macOS a restart writes Finder and Dock requests taken during graphics
/// startup, together with requests still queued, to a file named by `VECTORCRAFT_OPEN_HANDOFF`.
/// The new app queues them with `take_open_handoff`. This start retains the paths if the restart
/// fails.
fn restart(skip: &str, software: bool) -> std::io::Result<()> {
    restart_with(skip, software, crate::logging::installed(), |c| {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            Err(c.exec())
        }
        #[cfg(not(unix))]
        {
            c.spawn().map(|_| ())
        }
    })
}

/// [`restart`] with `logger` (the installed one, if any) and `launch`, which starts `c`.
pub(crate) fn restart_with(
    skip: &str,
    software: bool,
    logger: Option<&craft::platform::logs::AppLogger>,
    launch: impl FnOnce(&mut std::process::Command) -> std::io::Result<()>,
) -> std::io::Result<()> {
    log::logger().flush();
    let mut c = std::process::Command::new(std::env::current_exe()?);
    // The new app moves this run's log to `vectorcraft.1.log` (`docs/development.md`).
    if let Some(logger) = logger {
        crate::logging::hand_over_from(logger);
    }
    c.args(std::env::args_os().skip(1)).env(SKIP_ENV, skip);
    if software {
        c.envs(fallback_env().iter().copied());
    }
    #[cfg(target_os = "macos")]
    let handoff = {
        let queued = super::open_documents::restart_paths();
        if !queued.is_empty() {
            match write_open_handoff(&std::env::temp_dir(), &queued) {
                Ok(path) => {
                    c.env(OPEN_HANDOFF_ENV, &path);
                    Some(path)
                }
                Err(e) => {
                    log::warn!("the files macOS asked to open could not be passed to the new start ({e}): they won't open");
                    None
                }
            }
        } else {
            None
        }
    };
    let started = launch(&mut c);
    if started.is_err() {
        #[cfg(target_os = "macos")]
        if let Some(path) = handoff {
            let _ = std::fs::remove_file(path);
        }
        if let Some(logger) = logger {
            // This run goes on writing its log: keep the next start from moving it away.
            crate::logging::take_back_from(logger);
        }
    }
    started
}

/// Names the file in which a start that [`restart`]s hands the new app the files macOS asked it
/// to open.
#[cfg(target_os = "macos")]
pub const OPEN_HANDOFF_ENV: &str = "VECTORCRAFT_OPEN_HANDOFF";

/// The paths taken during graphics startup followed by those still queued, without duplicates.
#[cfg(any(target_os = "macos", test))]
pub(super) fn open_handoff_paths(taken: &[String], queued: &[String]) -> Vec<String> {
    let mut paths = Vec::new();
    for path in taken.iter().chain(queued) {
        if !paths.contains(path) {
            paths.push(path.clone());
        }
    }
    paths
}

/// Create a private handoff file in `dir` with each path ended by a NUL, which no path holds.
#[cfg(any(target_os = "macos", test))]
fn write_open_handoff(dir: &Path, paths: &[String]) -> std::io::Result<std::path::PathBuf> {
    let mut bytes = Vec::new();
    for p in paths {
        bytes.extend_from_slice(p.as_bytes());
        bytes.push(0);
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    for attempt in 0..128 {
        let path = dir.join(format!("vectorcraft-open-{}-{stamp}-{attempt}", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = file.write_all(&bytes) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path);
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "could not create an open-document handoff file"))
}

/// The files a [`restart`] handed this start in the file `OPEN_HANDOFF_ENV` names, removing the
/// file. None when it is unset or the file no longer exists; an error naming the file when it
/// exists but can't be read.
#[cfg(target_os = "macos")]
pub fn take_open_handoff() -> Result<Vec<String>, String> {
    let Some(f) = std::env::var_os(OPEN_HANDOFF_ENV) else { return Ok(Vec::new()) };
    let file = Path::new(&f);
    read_open_handoff(file).map_err(|e| format!("{}: {e}", file.display()))
}

/// The paths [`write_open_handoff`] wrote to `file`, which is then removed. None when `file`
/// does not exist; any other read error is returned.
#[cfg(any(target_os = "macos", test))]
fn read_open_handoff(file: &Path) -> std::io::Result<Vec<String>> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let _ = std::fs::remove_file(file);
    Ok(bytes.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect())
}

#[cfg(test)]
mod tests;
