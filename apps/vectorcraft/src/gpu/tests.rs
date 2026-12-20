use super::*;

fn gpu(name: &str, backend: Backend, device_type: DeviceType) -> Candidate {
    Candidate {
        name: name.into(),
        backend,
        device_type,
        vendor: 0,
        device: 0,
        pci_bus_id: String::new(),
        driver: String::new(),
        driver_info: String::new(),
        features: 36,
        usable: true,
    }
}

/// #11042: `WGPU_BACKEND` or `WGPU_ADAPTER_NAME` keeps the renderer it names on a start the app
/// made on the fallback renderer.
#[test]
fn an_explicit_graphics_choice_keeps_its_renderer_on_a_fallback_start() {
    assert!(uses_fallback(true, false));
    assert!(!uses_fallback(true, true));
    assert!(!uses_fallback(false, false));
    assert!(!uses_fallback(false, true));
    #[cfg(target_os = "macos")]
    {
        assert_eq!(renderer(uses_fallback(true, false)), eframe::Renderer::Glow);
        assert_eq!(renderer(uses_fallback(true, true)), eframe::Renderer::Wgpu);
    }
}

/// Files macOS asked a start to open before it started again on another renderer reach the new
/// start through the handoff file, names with spaces, newlines and a leading '-' included; the
/// file is removed once read, and a missing file hands over nothing.
#[test]
fn a_restart_hands_on_the_files_it_was_asked_to_open() {
    let dir = tempfile::Builder::new().prefix("vectorcraft-open-handoff-").tempdir().unwrap();
    let paths = vec!["/tmp/a b.ai".to_string(), "-c.svg".to_string(), "/tmp/two\nlines.pdf".to_string()];
    let file = write_open_handoff(dir.path(), &paths).unwrap();
    let second = write_open_handoff(dir.path(), &paths).unwrap();
    assert_ne!(file, second);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(read_open_handoff(&second).unwrap(), paths);
    assert_eq!(read_open_handoff(&file).unwrap(), paths);
    assert!(!file.exists());
    assert!(read_open_handoff(&file).unwrap().is_empty());
}

/// A handoff file that exists but can't be read (here a folder in its place) is an error, not
/// an empty list, so the start can say the files it was asked to open were lost.
#[test]
fn an_unreadable_handoff_file_is_an_error() {
    let dir = tempfile::Builder::new().prefix("vectorcraft-open-handoff-").tempdir().unwrap();
    let file = dir.path().join("vectorcraft-open-folder");
    std::fs::create_dir(&file).unwrap();
    assert!(read_open_handoff(&file).is_err());
    assert!(file.exists());
}

/// A restart keeps requests the first UI frame took before presentation and requests still queued.
#[test]
fn a_restart_keeps_taken_and_queued_finder_requests_without_duplicates() {
    let taken = vec!["/tmp/first.ai".to_string(), "/tmp/shared.svg".to_string(), "/tmp/first.ai".to_string()];
    let queued = vec!["/tmp/shared.svg".to_string(), "/tmp/later.pdf".to_string(), "/tmp/later.pdf".to_string()];
    assert_eq!(open_handoff_paths(&taken, &[]), ["/tmp/first.ai", "/tmp/shared.svg"]);
    assert_eq!(open_handoff_paths(&taken, &queued), ["/tmp/first.ai", "/tmp/shared.svg", "/tmp/later.pdf"]);
    assert_eq!(open_handoff_paths(&[], &queued), ["/tmp/shared.svg", "/tmp/later.pdf"]);
    assert!(open_handoff_paths(&[], &[]).is_empty());
}

/// #1459: a 9048 px wide window (two display scales' ratio past 8192) fits an adapter that
/// takes 16384 px textures.
#[test]
fn the_surface_may_be_as_large_as_the_adapter_allows() {
    let adapter = wgpu::Limits { max_texture_dimension_2d: 16384, ..wgpu::Limits::default() };
    let asked = wgpu::Limits { max_texture_dimension_2d: 8192, ..wgpu::Limits::default() };
    assert_eq!(device_limits(asked, &adapter).max_texture_dimension_2d, 16384);
}

/// #2105: a GPU that offers less than eframe asks for on any limit (here a Raspberry Pi 5's V3D 7.1:
/// 15 inter-stage variables on Vulkan, 4096 px textures on OpenGL) gets a device with what it
/// offers, instead of failing and leaving the window to the software rasterizer. A GPU that offers
/// more is asked for no more than before, except for the texture side.
#[test]
fn the_device_asks_for_no_more_than_the_adapter_offers() {
    let asked = wgpu::Limits { max_texture_dimension_2d: 8192, ..wgpu::Limits::default() };
    let vulkan = wgpu::Limits { max_inter_stage_shader_variables: 15, max_texture_dimension_2d: 7680, ..wgpu::Limits::default() };
    let limits = device_limits(asked.clone(), &vulkan);
    assert_eq!((limits.max_inter_stage_shader_variables, limits.max_texture_dimension_2d), (15, 7680));
    assert!(limits.check_limits(&vulkan), "{limits:?}");
    let gl = wgpu::Limits { max_texture_dimension_2d: 4096, ..wgpu::Limits::downlevel_webgl2_defaults() };
    let webgl2 = wgpu::Limits { max_texture_dimension_2d: 8192, ..wgpu::Limits::downlevel_webgl2_defaults() };
    let limits = device_limits(webgl2.clone(), &gl);
    assert_eq!(limits.max_texture_dimension_2d, 4096);
    assert!(limits.check_limits(&gl), "{limits:?}");
    let ample = wgpu::Limits { max_texture_dimension_2d: 8192, ..wgpu::Limits::default() };
    assert_eq!(device_limits(asked.clone(), &ample), asked);
    let better = wgpu::Limits { max_inter_stage_shader_variables: 31, max_texture_dimension_2d: 8192, ..wgpu::Limits::default() };
    assert_eq!(device_limits(asked.clone(), &better), asked, "never more than eframe asked for");
}

fn selected(
    candidates: &[Candidate],
    preference: &Preference,
    displays: &[DisplayGpu],
    compositor: Option<(u32, u32)>,
    named: Option<&str>,
    skip: &[String],
) -> Option<usize> {
    selected_with(candidates, preference, (None, named), displays, compositor, skip, &[]).0
}

fn selected_with(
    candidates: &[Candidate],
    preference: &Preference,
    debug: (Option<PowerPreference>, Option<&str>),
    displays: &[DisplayGpu],
    compositor: Option<(u32, u32)>,
    skip: &[String],
    crashed: &[String],
) -> (Option<usize>, Vec<Notice>, bool) {
    let mut candidates = candidates.to_vec();
    apply_shared_eligibility(&mut candidates);
    select_startup_adapter(&candidates, preference, debug, displays, compositor, skip, crashed)
        .map_or((None, Vec::new(), false), |selection| (Some(selection.index), selection.status.notices, selection.retried))
}

const NVIDIA_3090: (u32, u32) = (0x10de, 0x2204);
const AMD_IGPU: (u32, u32) = (0x1002, 0x164e);
const INTEL_IGPU: (u32, u32) = (0x8086, 0xa780);
const WARP: (u32, u32) = (0x1414, 0x008c);

fn pci_gpu(name: &str, backend: Backend, device_type: DeviceType, pci: (u32, u32)) -> Candidate {
    Candidate { vendor: pci.0, device: pci.1, ..gpu(name, backend, device_type) }
}

fn monitor(pci: (u32, u32)) -> DisplayGpu {
    DisplayGpu { pci, primary: false }
}

fn primary(pci: (u32, u32)) -> DisplayGpu {
    DisplayGpu { pci, primary: true }
}

/// The desktop of pdfcraft#378 as wgpu lists it on Windows: a Ryzen's integrated GPU without a
/// monitor and an RTX 3090 driving both monitors, each under Vulkan and DX12, then WARP and
/// OpenGL (which reports no device id).
fn ryzen_desktop() -> Vec<Candidate> {
    vec![
        pci_gpu("NVIDIA GeForce RTX 3090", Backend::Vulkan, DeviceType::DiscreteGpu, NVIDIA_3090),
        pci_gpu("AMD Radeon(TM) Graphics", Backend::Vulkan, DeviceType::IntegratedGpu, AMD_IGPU),
        pci_gpu("NVIDIA GeForce RTX 3090", Backend::Dx12, DeviceType::DiscreteGpu, NVIDIA_3090),
        pci_gpu("AMD Radeon(TM) Graphics", Backend::Dx12, DeviceType::IntegratedGpu, AMD_IGPU),
        pci_gpu("Microsoft Basic Render Driver", Backend::Dx12, DeviceType::Cpu, WARP),
        pci_gpu("NVIDIA GeForce RTX 3090/PCIe/SSE2", Backend::Gl, DeviceType::Other, (NVIDIA_3090.0, 0)),
    ]
}

/// pdfcraft#378: power saving picked the integrated GPU, whose driver reset when Windows had to
/// present its frames on the monitors of the NVIDIA card. The GPU that drives the displays now
/// comes first as a contextual shared Adapter preference; another GPU remains available after a failure.
#[test]
fn a_desktop_draws_on_the_gpu_that_drives_its_monitors() {
    let c = ryzen_desktop();
    for displays in [vec![primary(NVIDIA_3090)], vec![monitor(NVIDIA_3090)]] {
        assert_eq!(selected(&c, &Preference::Auto, &displays, None, None, &[]), Some(0));
    }
    assert_eq!(selected(&c, &Preference::LowPower, &[], None, None, &[]), Some(1));
    let skip = [key(&c[0]), key(&c[2])];
    assert_eq!(selected(&c, &Preference::Auto, &[primary(NVIDIA_3090)], None, None, &skip), Some(1));
}

/// A hybrid laptop: the panel (primary) on the integrated GPU, an external monitor on the
/// discrete one. Power saving and the display agree, in either enumeration order.
#[test]
fn a_hybrid_laptop_draws_on_the_integrated_gpu_that_drives_its_panel() {
    let c = ryzen_desktop();
    for displays in [vec![primary(AMD_IGPU), monitor(NVIDIA_3090)], vec![monitor(NVIDIA_3090), primary(AMD_IGPU)], vec![primary(AMD_IGPU)]] {
        assert_eq!(selected(&c, &Preference::Auto, &displays, None, None, &[]), Some(1));
    }
    let mut reversed = c.clone();
    reversed.reverse();
    let actual = selected(&reversed, &Preference::Auto, &[primary(AMD_IGPU)], None, None, &[]).unwrap();
    assert_eq!((reversed[actual].vendor, reversed[actual].device), AMD_IGPU);
}

/// A hybrid laptop whose Wayland compositor runs on the discrete GPU (Hyprland with
/// `AQ_DRM_DEVICES` naming it first), as Vulkan lists it there: the integrated GPU drives the
/// built-in panel, yet the compositor shows nothing it draws, and reports no error. The GPU the
/// compositor draws with comes first; without it, the panel's, as before.
#[test]
fn the_gpu_the_compositor_draws_with_comes_before_the_panels() {
    let c = ryzen_desktop();
    let panel = [primary(AMD_IGPU)];
    assert_eq!(selected(&c, &Preference::Auto, &panel, Some(NVIDIA_3090), None, &[]), Some(0));
    assert_eq!(selected(&c, &Preference::Auto, &panel, None, None, &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Auto, &panel, Some(NVIDIA_3090), Some("radeon"), &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Auto, &panel, Some((0x1af4, 0x1050)), None, &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Auto, &panel, Some(NVIDIA_3090), None, &[key(&c[0]), key(&c[2])]), Some(1));
}

/// A Windows desktop with a monitor on each GPU: the window opens on the primary display, so
/// its GPU draws, whichever kind it is.
#[test]
fn the_primary_display_decides_between_gpus_that_both_drive_a_monitor() {
    let c = ryzen_desktop();
    assert_eq!(selected(&c, &Preference::Auto, &[monitor(AMD_IGPU), primary(NVIDIA_3090)], None, None, &[]), Some(0));
    assert_eq!(selected(&c, &Preference::Auto, &[primary(AMD_IGPU), monitor(NVIDIA_3090)], None, None, &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Auto, &[monitor(AMD_IGPU), monitor(INTEL_IGPU)], None, None, &[]), Some(1));
}

/// A display with no usable match has the same result as an empty display list.
#[test]
fn displays_no_adapter_matches_leave_the_platform_default_in_charge() {
    let c = ryzen_desktop();
    let expected_automatic = if AUTOMATIC == PowerPreference::LowPower { 1 } else { 0 };
    for displays in [vec![monitor(INTEL_IGPU)], vec![primary((0, 0))], Vec::new()] {
        assert_eq!(selected(&c, &Preference::Auto, &displays, None, None, &[]), Some(expected_automatic));
        assert_eq!(selected(&c, &Preference::LowPower, &displays, None, None, &[]), Some(1));
    }
    assert_eq!(selected(&[], &Preference::Auto, &[primary(NVIDIA_3090)], None, None, &[]), None);
}

/// `WGPU_ADAPTER_NAME` and "can't present" still come before the displays.
#[test]
fn a_named_adapter_comes_before_the_one_driving_the_display() {
    let mut c = ryzen_desktop();
    assert_eq!(selected(&c, &Preference::Auto, &[primary(NVIDIA_3090)], None, Some("RADEON"), &[]), Some(1));
    c[0].usable = false;
    c[2].usable = false;
    assert_eq!(selected(&c, &Preference::Auto, &[primary(NVIDIA_3090)], None, None, &[]), Some(1));
}

#[test]
fn only_automatic_and_a_saved_adapter_can_use_display_context() {
    for preference in [Preference::Auto, Preference::Adapter(AdapterKey::default())] {
        assert!(uses_display_context(&preference, None));
        for env in [PowerPreference::LowPower, PowerPreference::HighPerformance, PowerPreference::None] {
            assert!(!uses_display_context(&preference, Some(env)));
            assert!(preferred_displays(&preference, Some(env)).is_empty());
            assert!(preferred_compositor(&preference, Some(env)).is_none());
        }
    }
    for preference in [Preference::LowPower, Preference::Software] {
        assert!(!uses_display_context(&preference, None));
        assert!(preferred_displays(&preference, None).is_empty());
        assert!(preferred_compositor(&preference, None).is_none());
    }
}

#[test]
fn pci_ids_come_from_windows_device_ids() {
    assert_eq!(pci_ids("PCI\\VEN_10DE&DEV_2204&SUBSYS_40421458&REV_A1"), Some(NVIDIA_3090));
    assert_eq!(pci_ids("PCI\\VEN_1002&DEV_164E&SUBSYS_88771043&REV_C1"), Some(AMD_IGPU));
    assert_eq!(pci_ids("pci\\ven_1002&dev_164e"), Some(AMD_IGPU));
    // Remote Desktop and other non-PCI display devices, and malformed ids.
    assert_eq!(pci_ids("ROOT\\BasicDisplay\\0000"), None);
    assert_eq!(pci_ids("PCI\\VEN_10DE&SUBSYS_40421458"), None);
    assert_eq!(pci_ids("PCI\\VEN_10DE&DEV_ZZZZ"), None);
    assert_eq!(pci_ids("VEN_&DEV_"), None);
    assert_eq!(pci_ids(""), None);
}

/// Whatever this machine has: every GPU listed is a PCI device, at most one drives the primary
/// display, and none is listed twice. (A headless CI runner may list none.)
#[cfg(windows)]
#[test]
fn windows_lists_each_gpu_with_a_monitor_once() {
    let gpus = windows_display_gpus();
    assert!(gpus.iter().filter(|g| g.primary).count() <= 1, "{gpus:?}");
    for (i, g) in gpus.iter().enumerate() {
        assert_ne!(g.pci.0, 0, "{gpus:?}");
        assert!(!gpus[..i].iter().any(|h| h.pci == g.pci), "{gpus:?}");
    }
}

#[test]
fn internal_panels_are_edp_lvds_and_dsi_connectors() {
    for name in ["eDP-1", "LVDS-1", "DSI-1"] {
        assert!(is_internal_panel(name), "{name}");
    }
    for name in ["DP-3", "HDMI-A-1", "DVI-D-1", "VGA-1", "Writeback-1", ""] {
        assert!(!is_internal_panel(name), "{name}");
    }
}

/// A sysfs like a hybrid laptop's with an external monitor: the panel and a disconnected port
/// on the integrated GPU (card0), the monitor on the discrete one (card1), and a card without
/// PCI ids. Each GPU is listed once, the one with the panel as primary.
#[test]
fn linux_display_gpus_come_from_the_connected_connectors() -> std::io::Result<()> {
    let temp = tempfile::Builder::new().prefix("vectorcraft-drm-").tempdir()?;
    let dir = temp.path();
    let card = |name: &str, (vendor, device): (u32, u32)| -> std::io::Result<()> {
        std::fs::create_dir_all(dir.join(name).join("device"))?;
        std::fs::write(dir.join(name).join("device/vendor"), format!("{vendor:#06x}\n"))?;
        std::fs::write(dir.join(name).join("device/device"), format!("{device:#06x}\n"))
    };
    let connector = |name: &str, status: &str| -> std::io::Result<()> {
        std::fs::create_dir_all(dir.join(name))?;
        std::fs::write(dir.join(name).join("status"), format!("{status}\n"))
    };
    card("card0", AMD_IGPU)?;
    card("card1", NVIDIA_3090)?;
    std::fs::create_dir_all(dir.join("card2"))?;
    connector("card0-eDP-1", "connected")?;
    connector("card0-HDMI-A-1", "disconnected")?;
    connector("card1-DP-1", "connected")?;
    connector("card1-DP-2", "connected")?;
    connector("card2-Virtual-1", "connected")?;
    std::fs::write(dir.join("renderD128"), "")?;
    let mut gpus = linux_display_gpus(dir);
    gpus.sort_by_key(|g| g.pci);
    assert_eq!(gpus, [primary(AMD_IGPU), monitor(NVIDIA_3090)]);
    assert!(linux_display_gpus(&dir.join("no such dir")).is_empty());
    Ok(())
}

#[test]
fn display_gpus_are_logged_as_pci_ids() {
    assert_eq!(primary(NVIDIA_3090).to_string(), "10de:2204 (primary)");
    assert_eq!(monitor(AMD_IGPU).to_string(), "1002:164e");
    let mut gpus = vec![];
    add_display_gpu(&mut gpus, NVIDIA_3090, false);
    add_display_gpu(&mut gpus, NVIDIA_3090, true);
    add_display_gpu(&mut gpus, AMD_IGPU, false);
    assert_eq!(gpus, [primary(NVIDIA_3090), monitor(AMD_IGPU)]);
}

/// The machine of #502 as Vulkan lists it with Mesa's device-select layer: the GPU KDE's
/// compositor runs on (NVIDIA) first, then the Ryzen's integrated GPU, Mesa's software
/// renderer, and OpenGL.
fn issue_502() -> Vec<Candidate> {
    vec![
        gpu("NVIDIA GeForce RTX 5070", Backend::Vulkan, DeviceType::DiscreteGpu),
        gpu("AMD Ryzen 9 7900X (RADV RAPHAEL_MENDOCINO)", Backend::Vulkan, DeviceType::IntegratedGpu),
        gpu("llvmpipe (LLVM 20.1.8, 256 bits)", Backend::Vulkan, DeviceType::Cpu),
        gpu("NVIDIA GeForce RTX 5070/PCIe/SSE2", Backend::Gl, DeviceType::Other),
    ]
}

#[test]
fn automatic_keeps_the_systems_order_on_linux_and_saves_power_elsewhere() {
    let candidates = issue_502();
    assert_eq!(automatic_preference(&candidates, &[], None, PowerPreference::None), Preference::Adapter(AdapterKey::of(&candidates[0])));
    let reversed = [candidates[2].clone(), candidates[3].clone(), candidates[1].clone(), candidates[0].clone()];
    assert_eq!(automatic_preference(&reversed, &[], None, PowerPreference::None), Preference::Adapter(AdapterKey::of(&candidates[1])));
    assert_eq!(
        craft_gpu_device::select(&candidates, &automatic_preference(&candidates, &[], None, PowerPreference::LowPower)).map(|s| s.index),
        Some(1)
    );
    let expected = if AUTOMATIC == PowerPreference::LowPower { 1 } else { 0 };
    assert_eq!(selected(&candidates, &Preference::Auto, &[], None, None, &[]), Some(expected));
}

#[test]
fn shared_preferences_and_missing_choices_keep_the_shared_fallback_notices() {
    let c = ryzen_desktop();
    assert_eq!(selected(&c, &Preference::LowPower, &[], None, None, &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Software, &[], None, None, &[]), Some(4));
    let missing = AdapterKey { name: "unplugged".into(), backend: "vulkan".into(), vendor: 0x1002, device: 0xffff, ..Default::default() };
    let (actual, notices, _) = selected_with(&c, &Preference::Adapter(missing.clone()), (None, None), &[primary(AMD_IGPU)], None, &[], &[]);
    assert_eq!(actual, Some(1));
    assert!(notices.contains(&Notice::AdapterMissing(missing.clone())));
    assert_eq!(selected(&c, &Preference::Adapter(missing), &[primary(AMD_IGPU)], Some(NVIDIA_3090), None, &[]), Some(0));
    let saved = Preference::Adapter(AdapterKey::of(&c[0]));
    assert_eq!(selected(&c, &saved, &[primary(AMD_IGPU)], None, None, &[]), Some(0));
    assert_eq!(selected(&c, &saved, &[primary(AMD_IGPU)], None, None, &[key(&c[0])]), Some(1));
    let no_software = &c[..4];
    let (_, notices, _) = selected_with(no_software, &Preference::Software, (None, None), &[], None, &[], &[]);
    assert!(notices.contains(&Notice::NoSoftwareAdapter));
}

#[test]
fn startup_recovery_keeps_adapter_identity_and_saved_notices_on_the_selected_attempt() {
    let mut candidates = ryzen_desktop();
    apply_shared_eligibility(&mut candidates);
    let saved_key = AdapterKey::of(&candidates[0]);
    let saved = Preference::Adapter(saved_key.clone());
    let display = [primary(AMD_IGPU)];
    let crashed = [key(&candidates[0])];
    let only_saved = &candidates[..1];
    let retry = select_startup_adapter(only_saved, &saved, (None, None), &display, None, &[], &crashed).unwrap();
    assert!(retry.retried);
    assert_eq!(retry.index, 0);
    assert_eq!(retry.key, saved_key);
    assert!(retry.status.saved_preference);
    assert!(retry.status.notices.is_empty(), "the failed first attempt does not leak a missing adapter notice");
    assert!(select_startup_adapter(only_saved, &saved, (None, None), &display, None, &crashed, &crashed).is_none());

    let fallback = select_startup_adapter(&candidates, &saved, (None, None), &display, None, &crashed, &[]).unwrap();
    assert_eq!(fallback.index, 1);
    assert_eq!(fallback.key, AdapterKey::of(&candidates[1]));
    assert!(fallback.status.saved_preference);
    assert_eq!(fallback.status.notices, [Notice::AdapterMissing(saved_key)]);
    assert!(!fallback.retried);

    let name = candidates[1].name.as_str();
    let overridden = select_startup_adapter(&candidates, &saved, (None, Some(name)), &display, None, &crashed, &[]).unwrap();
    assert_eq!(overridden.index, 1);
    assert_eq!(overridden.key, AdapterKey::of(&candidates[1]));
    assert!(!overridden.status.saved_preference, "changing Preferences cannot supersede a matched name override");
    assert!(overridden.status.notices.is_empty(), "the named override does not fall back from a saved adapter");

    let low = (Some(PowerPreference::LowPower), Some("no such adapter"));
    let power_override = select_startup_adapter(&candidates, &saved, low, &display, None, &[], &[]).unwrap();
    assert_eq!(power_override.index, 1);
    assert!(!power_override.status.saved_preference, "changing Preferences cannot supersede a power override");
    assert!(power_override.status.notices.is_empty());

    let unmatched = (None, Some("no such adapter"));
    let retained = select_startup_adapter(&candidates, &saved, unmatched, &display, None, &[], &[]).unwrap();
    assert_eq!(retained.index, 0);
    assert!(retained.status.saved_preference, "an unmatched name leaves the saved preference in use");
}

/// A dual-GPU Mac reports both GPUs under Metal with no PCI ids (#651): their keys still
/// differ, so when the integrated GPU fails, the restart renders on the discrete one.
#[test]
fn gpus_without_pci_ids_are_told_apart_by_name() {
    let c = [gpu("Metal, first", Backend::Metal, DeviceType::IntegratedGpu), gpu("Metal, second", Backend::Metal, DeviceType::IntegratedGpu)];
    assert_ne!(key(&c[0]), key(&c[1]));
    assert_eq!(parse_skip(&encode_skip(&[key(&c[0])])), [key(&c[0])]);
    assert_eq!(selected(&c, &Preference::Auto, &[], None, None, &[key(&c[0])]), Some(1));
}

#[test]
fn a_first_frame_that_never_reaches_the_screen_hangs_its_adapter() {
    let s = Duration::from_secs;
    // The second frame began: the first was presented.
    assert_eq!(first_frame(2, s(60), Some(s(1)), false), FirstFrame::Shown);
    // The first frame built and not yet presented: waited for, then given up on (#964), counting
    // from when its UI pass ended.
    assert_eq!(first_frame(1, s(3), Some(s(1)), false), FirstFrame::Wait);
    assert_eq!(first_frame(1, FIRST_FRAME_TIMEOUT, Some(FIRST_FRAME_TIMEOUT), false), FirstFrame::Hung);
    assert_eq!(first_frame(1, s(45), Some(s(5)), false), FirstFrame::Wait, "a first frame built slowly gets its full time to show");
    assert_eq!(first_frame(1, FIRST_FRAME_TIMEOUT, None, false), FirstFrame::Hung);
    // The first frame still being built: the app's work, not the adapter's (#5160).
    assert_eq!(first_frame(0, s(3), None, false), FirstFrame::Wait);
    assert_eq!(first_frame(0, FIRST_FRAME_TIMEOUT, None, false), FirstFrame::Busy);
    assert_eq!(first_frame(0, s(600), None, false), FirstFrame::Busy, "never a restart without an adapter");
    // A window minimized at the start may not draw again until restored.
    assert_eq!(first_frame(1, s(60), Some(s(60)), true), FirstFrame::Shown);
    // A hung adapter is left out once, like one that failed.
    let skip = vec!["Dx12:10de:28a0".to_string()];
    assert_eq!(restart_without(true, 1, Some("Dx12:10de:28a0"), &skip), None);
    assert_eq!(restart_without(true, 1, Some("Dx12:8086:a7a8"), &skip), Some("Dx12:8086:a7a8"));
}

#[test]
fn a_restart_tries_the_next_adapter() {
    let c = ryzen_desktop();
    let first = selected(&c, &Preference::Auto, &[], None, None, &[]).unwrap();
    let skip = [key(&c[first])];
    let second = selected(&c, &Preference::Auto, &[], None, None, &skip).unwrap();
    assert_ne!(key(&c[first]), key(&c[second]));
    assert_eq!(selected(&c, &Preference::Adapter(AdapterKey::of(&c[first])), &[], None, None, &skip), Some(second));
}

#[test]
fn adapters_that_cannot_present_to_the_window_are_never_tried() {
    let mut c = ryzen_desktop();
    for candidate in &mut c {
        candidate.usable = false;
    }
    assert_eq!(selected(&c, &Preference::Auto, &[], None, None, &[]), None);
    c[4].usable = true;
    assert_eq!(selected(&c, &Preference::Auto, &[primary(NVIDIA_3090)], None, Some("NVIDIA"), &[]), Some(4));
}

#[test]
fn wgpu_adapter_name_picks_an_adapter_first_and_the_rest_stay_as_fallbacks() {
    let c = ryzen_desktop();
    assert_eq!(selected(&c, &Preference::Auto, &[], None, Some("radeon"), &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Auto, &[], None, Some("radeon"), &[key(&c[1])]), Some(3));
    let expected = if AUTOMATIC == PowerPreference::LowPower { 1 } else { 0 };
    assert_eq!(selected(&c, &Preference::Auto, &[], None, Some("missing"), &[]), Some(expected));
}

/// A Windows machine lists every GPU twice (Vulkan and DX12): power saving still takes the
/// integrated GPU first, as wgpu's own choice did (#306), each GPU through DX12 first (#545).
#[test]
fn hybrid_laptop_on_windows_renders_on_the_integrated_gpu_with_power_saving() {
    let c = ryzen_desktop();
    assert_eq!(selected(&c, &Preference::LowPower, &[primary(NVIDIA_3090)], None, None, &[]), Some(1));
    assert_eq!(selected(&c, &Preference::Auto, &[primary(NVIDIA_3090)], None, None, &[]), Some(0));
}

/// The machine of #545: one Intel GPU, whose Vulkan driver made the window flicker black.
/// DX12 comes first whatever the preference; Vulkan stays a fallback, and `WGPU_ADAPTER_NAME`
/// or a restart leaving DX12 out still reach it.
#[test]
fn a_saved_adapter_keeps_its_backend_and_bus_when_the_list_is_reordered() {
    let mut c = ryzen_desktop();
    c[0].pci_bus_id = "0000:01:00.0".into();
    let wanted = AdapterKey::of(&c[0]);
    c.swap(0, 2);
    let index = selected(&c, &Preference::Adapter(wanted.clone()), &[], None, None, &[]).unwrap();
    assert_eq!(AdapterKey::of(&c[index]), wanted, "a saved full key survives enumeration reorder");
    let other_bus = Candidate { pci_bus_id: "0000:02:00.0".into(), ..c[index].clone() };
    c.insert(0, other_bus);
    let index = selected(&c, &Preference::Adapter(wanted.clone()), &[], None, None, &[]).unwrap();
    assert_eq!(AdapterKey::of(&c[index]), wanted);
}

#[test]
fn the_native_descriptor_is_shared_and_saved_choice_does_not_mask_backends() {
    let descriptor = craft_gpu_device::native_descriptor();
    assert!(descriptor.backends.contains(Backends::VULKAN));
    if cfg!(windows) {
        assert!(!descriptor.backends.contains(Backends::GL));
    }
    let c = ryzen_desktop();
    let saved = Preference::Adapter(AdapterKey::of(&c[2]));
    assert_eq!(selected(&c, &saved, &[], None, None, &[]), Some(2), "saved choice picks an adapter, never changes the instance mask");
}

#[test]
fn windows_lists_opengl_once_a_start_leaves_an_adapter_out() {
    let crashed = LeftOut { adapters: vec![key(&issue_2243()[0])], ..LeftOut::default() };
    assert!(windows_opengl(&crashed));
}

/// OpenGL stays where it drew before #4150's fix: a GPU without a Direct3D 12 driver (DX12 lists
/// WARP alone) and an adapter `WGPU_ADAPTER_NAME` names; a start with a DX12 GPU lists DX12 alone.
#[test]
fn windows_lists_opengl_without_a_dx12_gpu_or_with_an_adapter_named() {
    let start = LeftOut::default();
    let asked = std::cell::Cell::new(false);
    let hardware = |found: bool| {
        asked.set(true);
        found
    };
    assert!(!opengl_needed(&start, false, false, || hardware(true)), "a DX12 GPU: DX12 alone (#4150)");
    assert!(asked.replace(false));
    assert!(opengl_needed(&start, false, false, || hardware(false)), "WARP alone: the GPU draws through OpenGL, not the CPU");
    assert!(opengl_needed(&start, false, true, || hardware(true)), "a named adapter may be an OpenGL one");
    assert!(opengl_needed(&start, true, false, || hardware(true)), "a restart left an adapter out");
    assert!(any_hardware(&[DeviceType::Cpu, DeviceType::IntegratedGpu]));
    assert!(any_hardware(&[DeviceType::VirtualGpu]));
    assert!(!any_hardware(&[DeviceType::Cpu]), "WARP");
    assert!(!any_hardware(&[]), "Windows 7");
}

#[test]
fn power_preference_follows_the_environment_then_the_preference() {
    let c = ryzen_desktop();
    assert_eq!(
        effective_preference(&c, &Preference::Software, Some(PowerPreference::LowPower), &[primary(NVIDIA_3090)], None, None).0,
        Preference::LowPower
    );
    for env in [PowerPreference::None, PowerPreference::HighPerformance] {
        assert_eq!(effective_preference(&c, &Preference::LowPower, Some(env), &[primary(AMD_IGPU)], None, None).0, Preference::Auto);
    }
    assert_eq!(effective_preference(&c, &Preference::Software, None, &[], None, None).0, Preference::Software);
}

/// The preference the engine saves is the one the app reads back before the window opens.
#[test]
fn the_saved_engine_preference_is_found() {
    let mut prefs = vectorcraft_engine::Prefs::default();
    assert_eq!(prefs.gpu_preference, Preference::Auto);
    for preference in [Preference::Auto, Preference::LowPower, Preference::Software, Preference::Adapter(AdapterKey::of(&ryzen_desktop()[2]))] {
        prefs.gpu_preference = preference.clone();
        assert_eq!(prefs.to_json().get("gpuPreference"), Some(&serde_json::json!(preference)));
    }
    for (value, power) in [("lowPower", PowerPreference::LowPower), ("highPerformance", PowerPreference::HighPerformance)] {
        let migrated: vectorcraft_engine::Prefs = serde_json::from_value(serde_json::json!({"gpuPreference": value})).unwrap();
        assert_eq!(migrated.gpu_preference.power(), power);
    }
}

#[test]
fn skipped_adapters_parse_from_a_comma_separated_list() {
    assert_eq!(parse_skip("Vulkan:1002:164e, Gl:10de:2f04,,"), ["Vulkan:1002:164e", "Gl:10de:2f04"]);
    assert!(parse_skip("").is_empty());
    assert!(parse_skip("[{broken").is_empty());
    let mut c = ryzen_desktop();
    c[0].name = "GPU, same label".into();
    c[0].pci_bus_id = "0000:01:00.0".into();
    c[0].driver = "driver, with comma".into();
    let token = key(&c[0]);
    assert_eq!(parse_skip(&encode_skip(std::slice::from_ref(&token))), [token]);
    let same = Candidate { pci_bus_id: "0000:02:00.0".into(), ..c[0].clone() };
    c.insert(1, same);
    assert!(!excluded(&c, 0, &[legacy_key(&c[0])]), "old ambiguous keys cannot poison two buses");
    assert!(excluded(&c, 0, &[key(&c[0])]));
    assert!(!excluded(&c, 1, &[key(&c[0])]));
}

#[test]
fn panics_in_wgpu_egui_wgpu_and_naga_are_graphics_failures() {
    for file in [
        "/home/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/egui-wgpu-0.36.2/src/winit.rs",
        r"C:\Users\u\.cargo\registry\src\index.crates.io-1949cf8c6b5b557f\wgpu-core-30.0.1\src\device\mod.rs",
        "/rustc/deps/wgpu-hal-30.0.1/src/vulkan/adapter.rs",
        "naga-30.0.0/src/back/spv/writer.rs",
        // The egui fork's git checkout, whose crate folders carry no version.
        "/home/u/.cargo/git/checkouts/egui-057e9a0485eda407/399fc6e/crates/egui-wgpu/src/winit.rs",
        // The OpenGL renderer macOS starts on when Metal lists no adapter (#11042).
        "/Users/u/.cargo/git/checkouts/egui-057e9a0485eda407/399fc6e/crates/egui_glow/src/painter.rs",
        "/Users/u/.cargo/git/checkouts/egui-057e9a0485eda407/399fc6e/crates/eframe/src/native/glow_integration.rs",
        "/Users/u/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/glutin-0.32.3/src/api/cgl/context.rs",
    ] {
        assert!(in_graphics_stack(file), "{file}");
    }
    for file in [
        "apps/vectorcraft/src/main.rs",
        "/home/wgpu/vectorcraft/crates/ui-egui/src/lib.rs",
        "egui-0.36.2/src/context.rs",
        "winit-0.30.12/src/x.rs",
        "/home/u/.cargo/git/checkouts/egui-057e9a0485eda407/399fc6e/crates/eframe/src/native/run.rs",
        "/home/u/.cargo/git/checkouts/egui-057e9a0485eda407/399fc6e/crates/egui/src/context.rs",
    ] {
        assert!(!in_graphics_stack(file), "{file}");
    }
}

#[test]
fn only_a_graphics_failure_while_starting_up_restarts_without_the_adapter() {
    let amd = Some("Vulkan:1002:164e");
    assert_eq!(restart_without(true, 0, amd, &[]), amd);
    assert_eq!(restart_without(true, STARTUP_FRAMES - 1, amd, &[]), amd);
    // After start-up the adapter has shown frames; a lost window is something else.
    assert_eq!(restart_without(true, STARTUP_FRAMES, amd, &[]), None);
    // A bug outside the graphics, or no adapter picked: nothing another adapter would change.
    assert_eq!(restart_without(false, 0, amd, &[]), None);
    assert_eq!(restart_without(true, 0, None, &[]), None);
    // Never the same adapter twice, so restarts end.
    assert_eq!(restart_without(true, 0, amd, &["Vulkan:1002:164e".into()]), None);
}

#[test]
fn a_normal_exit_or_another_failure_does_not_restart() {
    let startup = Startup::default();
    assert_eq!(finish(Ok(Ok(())), &startup), Ok(()));
    let _ = startup.adapter.set("Vulkan:1002:164e".into());
    GRAPHICS_PANIC.store(false, Ordering::Relaxed);
    assert_eq!(finish(Err("a bug".into()), &startup), Err("a bug".into()));
    // The same, decided without starting anything.
    let amd = Some("Vulkan:1002:164e");
    for software in [Software::Possible, Software::Tried, Software::Unavailable] {
        assert_eq!(next(None, false, 0, amd, vec![], software), Next::Done);
        assert_eq!(next(Some("a bug".into()), false, 0, None, vec![], software), Next::Stop("a bug".into()));
        // A failure after start-up, or on an adapter already left out, is not the start's.
        assert_eq!(next(Some("lost".into()), true, STARTUP_FRAMES, amd, vec![], software), Next::Stop(format!("lost ({HELP})")));
        let skip = vec!["Vulkan:1002:164e".to_string()];
        assert_eq!(next(Some("lost".into()), true, 0, amd, skip, software), Next::Stop(format!("lost ({HELP})")));
    }
    // An adapter that failed while starting up is left out, never with the software renderer.
    assert_eq!(
        next(Some("lost".into()), true, 0, amd, vec!["Gl:8086:0046".into()], Software::Possible),
        Next::Restart { skip: vec!["Gl:8086:0046".into(), "Vulkan:1002:164e".into()], software: false }
    );
}

/// #2654: on a ThinkPad T510 with Intel's Ironlake graphics, whose driver offers neither Vulkan
/// nor OpenGL 3.3 or OpenGL ES 3.0, wgpu started no backend, so the window's surface failed before
/// any adapter was listed and the app ended; started with `LIBGL_ALWAYS_SOFTWARE=1`, it ran on
/// llvmpipe. With no adapter picked, Linux starts once more on Mesa's software renderer, keeping
/// the adapters already left out, and the error after that says what the driver needs.
#[test]
fn a_start_no_adapter_can_show_tries_the_software_renderer_once() {
    let surface = "WGPU error: Failed to create surface for any enabled backend: {}";
    let skip = vec!["Vulkan:8086:0046".to_string()];
    assert_eq!(next(Some(surface.into()), true, 0, None, skip.clone(), Software::Possible), Next::Restart { skip: skip.clone(), software: true });
    // No adapter left that can show the window, after restarts without each.
    let none = "WGPU error: Adapter selection failed: no graphics adapter can show the window";
    assert_eq!(next(Some(none.into()), true, 0, None, skip.clone(), Software::Possible), Next::Restart { skip: skip.clone(), software: true });
    // Already on the software renderer: the app ends, saying what the window needs.
    let Next::Stop(tried) = next(Some(surface.into()), true, 0, None, skip.clone(), Software::Tried) else {
        panic!("a start already on the software renderer starts again")
    };
    assert!(tried.starts_with(surface), "{tried}");
    assert!(tried.contains(&format!("not even {FALLBACK}")) && tried.contains(NEEDS) && tried.contains(HELP), "{tried}");
    // Windows or a backend the user chose: no software renderer to start on.
    let Next::Stop(unavailable) = next(Some(surface.into()), true, 0, None, skip, Software::Unavailable) else {
        panic!("a start without the software renderer starts again")
    };
    assert!(unavailable.contains(NEEDS) && unavailable.contains(HELP) && !unavailable.contains("Mesa"), "{unavailable}");
    // A failure outside the graphics never starts again.
    assert_eq!(next(Some("a bug".into()), false, 0, None, vec![], Software::Possible), Next::Stop("a bug".into()));
}

/// The fallback start is tried on every platform but Windows, once, and never when the user names
/// the backend or the adapter.
#[test]
fn the_fallback_renderer_is_tried_once_and_not_on_windows_or_an_explicit_choice() {
    assert_eq!(Software::decide(false, false, false), Software::Possible);
    assert_eq!(Software::decide(false, false, true), Software::Tried);
    assert_eq!(Software::decide(true, false, false), Software::Unavailable);
    assert_eq!(Software::decide(false, true, false), Software::Unavailable);
    // The error an adapter selector returns is wgpu's, so it can start again; the app's own is not.
    let none = egui_wgpu_error("no graphics adapter can show the window (power preference LowPower, 0 adapters)");
    assert!(graphics_error(&none));
    assert!(!graphics_error(&eframe::Error::AppCreation("a bug".into())));
}

fn egui_wgpu_error(message: &str) -> eframe::Error {
    eframe::Error::Wgpu(eframe::egui_wgpu::WgpuError::CustomNativeAdapterSelectionError(message.into()))
}

/// Linux and the BSDs start again on Mesa's software renderer through wgpu's OpenGL backend.
#[cfg(not(target_os = "macos"))]
#[test]
fn linux_starts_again_on_mesa_through_wgpu() {
    assert_eq!(renderer(true), eframe::Renderer::Wgpu);
    assert!(fallback_env().contains(&("LIBGL_ALWAYS_SOFTWARE", "1")));
    assert!(fallback_env().contains(&(SOFTWARE_ENV, "1")));
}

/// #11042: on an iMac whose AMD Radeon HD 6770M has no Metal support, Metal listed no adapter
/// ("power preference LowPower, 0 adapters") and the app ended without a window. Such a start now
/// starts again with eframe's OpenGL renderer, and only when that fails too does the app end,
/// saying the window needs Metal or OpenGL.
#[cfg(target_os = "macos")]
#[test]
fn a_mac_without_a_metal_adapter_starts_again_with_opengl() {
    // A launch with `WGPU_BACKEND`, `WGPU_ADAPTER_NAME` or the fallback's own variable set decides
    // otherwise, by design.
    if explicit_choice() || software_start() {
        return;
    }
    let why = egui_wgpu_error("no graphics adapter can show the window (power preference LowPower, 0 adapters)").to_string();
    assert_eq!(next(Some(why), true, 0, None, vec![], Software::from_env()), Next::Restart { skip: vec![], software: true });
    assert_eq!(renderer(true), eframe::Renderer::Glow);
    assert_eq!(renderer(false), eframe::Renderer::Wgpu);
    // The system's OpenGL draws the window: Mesa's variable has no place on a Mac.
    assert_eq!(fallback_env(), [(SOFTWARE_ENV, "1")]);
    // The OpenGL renderer failing too ends the app with what the window needs.
    let gl = eframe::Error::OpenGL(eframe::egui_glow::PainterError::from("no GL context".to_string()));
    assert!(graphics_error(&gl));
    let Next::Stop(stopped) = next(Some(gl.to_string()), true, 0, None, vec![], Software::Tried) else {
        panic!("a start already on OpenGL starts again")
    };
    assert!(stopped.contains("not even the OpenGL renderer") && stopped.contains("Metal or OpenGL"), "{stopped}");
}

/// A log folder of its own for each test.
struct TestDir(tempfile::TempDir);

impl std::ops::Deref for TestDir {
    type Target = std::path::Path;

    fn deref(&self) -> &Self::Target {
        self.0.path()
    }
}

impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
        self.0.path()
    }
}

fn start_dir(tag: &str) -> TestDir {
    TestDir(tempfile::Builder::new().prefix(&format!("vectorcraft-gpu-start-{tag}-")).tempdir().unwrap())
}

/// A start that ends frees the start file even while another handle to it is open, as a child
/// process that is starting holds one: the next start reads the file instead of taking it for
/// another copy of the app that is starting.
#[test]
fn an_ended_start_frees_the_start_file_while_a_copy_of_its_handle_is_open() {
    let dir = start_dir("copy");
    let starting = Startup::default();
    starting.track(&dir, &Preference::Auto, false);
    let copy = starting.start.lock().unwrap().as_ref().expect("the start holds the file").file.try_clone().unwrap();
    assert!(StartFile::open(&dir).unwrap().is_none(), "the start file is locked while startup is in progress");
    starting.ended();
    let (_file, record) = StartFile::open(&dir).unwrap().expect("an ended start frees the file even with a copied handle");
    assert_eq!(record.expect("the start record is still readable").starting, None);
    drop(copy);
}

/// What a start in `dir` leaves out; it then ends without crashing.
fn next_start(dir: &std::path::Path, explicit: bool) -> LeftOut {
    let s = Startup::default();
    let left_out = s.track(dir, &Preference::Auto, explicit);
    s.ended();
    left_out
}

/// The machine of #2243: one Intel UHD Graphics 605, listed through DX12 and OpenGL, and
/// Windows' software adapter.
fn issue_2243() -> Vec<Candidate> {
    vec![
        pci_gpu("Intel(R) UHD Graphics 605", Backend::Dx12, DeviceType::IntegratedGpu, (0x8086, 0x3184)),
        pci_gpu("Microsoft Basic Render Driver", Backend::Dx12, DeviceType::Cpu, (0x1414, 0x008c)),
        pci_gpu("Intel(R) UHD Graphics 605", Backend::Gl, DeviceType::Other, (0x8086, 0)),
    ]
}

/// #2243: an exact crashed adapter stays excluded after a successful start on another adapter.
#[test]
fn a_start_that_never_showed_a_frame_leaves_its_adapter_out_of_the_next() {
    let dir = start_dir("crash");
    let c = issue_2243();
    let first = Startup::default();
    assert_eq!(first.track(&dir, &Preference::Auto, false), LeftOut::default());
    first.picked(&AdapterKey::of(&c[0]), &c[0].name, true);
    drop(first);
    let second = Startup::default();
    let left_out = second.track(&dir, &Preference::Auto, false);
    assert_eq!(left_out.adapters, [key(&c[0])]);
    assert_eq!(left_out.crash, Some(Crash::Adapter { key: key(&c[0]), name: c[0].name.clone() }));
    assert_eq!(left_out.listing, ListingRecovery::Normal);
    assert_eq!(left_out.listing, ListingRecovery::Normal);
    let selected = selected(&c, &Preference::Auto, &[], None, None, &left_out.adapters).unwrap();
    assert_ne!(AdapterKey::of(&c[selected]), AdapterKey::of(&c[0]));
    second.picked(&AdapterKey::of(&c[selected]), &c[selected].name, true);
    second.presented();
    let third = Startup::default();
    let left_out = third.track(&dir, &Preference::Auto, false);
    assert_eq!(left_out.adapters, [key(&c[0])], "kept");
    assert_eq!(left_out.crash, None, "the note is shown once");
    third.ended();
}

/// A start whose first frame reached the screen, or that ended without crashing (a normal exit,
/// an error, a restart on another adapter), leaves nothing out of the next.
#[test]
fn a_start_that_showed_its_first_frame_or_ended_is_cleared() {
    let dir = start_dir("shown");
    let c = issue_2243();
    for end in [Startup::presented as fn(&Startup), Startup::ended] {
        let first = Startup::default();
        first.track(&dir, &Preference::Auto, false);
        first.picked(&AdapterKey::of(&c[0]), &c[0].name, true);
        end(&first);
        drop(first);
        assert_eq!(next_start(&dir, false), LeftOut::default());
    }
    // So does a start that ended before it picked an adapter.
    let first = Startup::default();
    first.track(&dir, &Preference::Auto, false);
    assert!(finish(Ok(Ok(())), &first).is_ok());
    drop(first);
    assert_eq!(next_start(&dir, false), LeftOut::default());
}

/// The process ended while the adapters were being listed (wgpu's DX12 backend creates a
/// device on each GPU to list it): the next starts list OpenGL's adapters alone, except on
/// macOS, where wgpu has none.
#[test]
fn a_crash_while_listing_lists_opengl_alone() {
    let dir = start_dir("listing");
    let first = Startup::default();
    first.track(&dir, &Preference::Auto, false);
    drop(first);
    let second = Startup::default();
    let left_out = second.track(&dir, &Preference::Auto, false);
    assert!(left_out.adapters.is_empty());
    if cfg!(target_os = "macos") {
        assert_eq!(left_out, LeftOut::default());
    } else {
        assert_eq!(left_out.crash, Some(Crash::Listing));
        assert_eq!(left_out.listing, ListingRecovery::OpenGl);
        for (native, windows, expected) in [
            (Backends::DX12 | Backends::GL, true, Backends::GL),
            (Backends::PRIMARY | Backends::GL, false, Backends::GL),
            (Backends::METAL, false, Backends::METAL),
        ] {
            assert_eq!(
                instance_backends(native, windows, &Preference::Auto, (None, None), None, left_out.listing, || panic!("no recovery probe")),
                expected,
            );
        }
    }
    // Listing OpenGL alone found nothing that can show the window: the next start lists every
    // backend again.
    second.none_left();
    second.ended();
    assert_eq!(next_start(&dir, false), LeftOut::default());
}

fn saved_backend_listing_recovery(backend: &str) {
    let saved = Preference::Adapter(AdapterKey { backend: backend.into(), ..Default::default() });
    let (initial, _) = StartRecord::begin(None, "test", &saved);
    let (mut recovering, crash) = StartRecord::begin(Some(initial), "test", &saved);
    assert_eq!(crash, Some(Crash::Listing));
    let listing = recovering.listing_recovery(&saved, true);
    assert_eq!(listing, ListingRecovery::Dx12);
    let backends = |listing, override_mask| {
        instance_backends(Backends::PRIMARY, true, &saved, (None, None), override_mask, listing, || panic!("no recovery probe"))
    };
    assert_eq!(backends(listing, None), Backends::DX12);
    assert_eq!(backends(listing, Some(Backends::VULKAN)), Backends::VULKAN);

    recovering.starting.as_mut().unwrap().recovering_dx12 = true;
    let (after_crash, crash) = StartRecord::begin(StartRecord::parse(&recovering.to_json()), "test", &saved);
    assert_eq!(crash, Some(Crash::Listing));
    assert_eq!(backends(after_crash.listing_recovery(&saved, true), None), Backends::GL);

    let mut no_usable_dx12 = recovering.clone();
    no_usable_dx12.dx12_unavailable = true;
    no_usable_dx12.ended();
    let (after_no_adapter, crash) = StartRecord::begin(StartRecord::parse(&no_usable_dx12.to_json()), "test", &saved);
    assert_eq!(crash, None);
    assert_eq!(backends(after_no_adapter.listing_recovery(&saved, true), None), Backends::GL);

    recovering.picked(&AdapterKey { backend: "dx12".into(), ..Default::default() }, "Direct3D 12 adapter", true);
    recovering.presented();
    let (next_start, crash) = StartRecord::begin(StartRecord::parse(&recovering.to_json()), "test", &saved);
    assert_eq!(crash, None);
    assert_eq!(backends(next_start.listing_recovery(&saved, true), None), Backends::DX12);
}

#[test]
fn a_saved_vulkan_listing_crash_tries_dx12_before_opengl() {
    saved_backend_listing_recovery("vulkan");
}

#[test]
fn a_saved_opengl_listing_crash_tries_dx12_before_opengl() {
    saved_backend_listing_recovery("gl");
}

/// An explicit backend or adapter debug choice ignores historical crashes; when that
/// start shows its first frame on the adapter that crashed, the adapter counts again.
#[test]
fn wgpu_backend_or_adapter_name_ignores_the_crashes() {
    let dir = start_dir("explicit");
    let c = issue_2243();
    let first = Startup::default();
    first.track(&dir, &Preference::Auto, false);
    first.picked(&AdapterKey::of(&c[0]), &c[0].name, true);
    drop(first);
    assert_eq!(next_start(&dir, true), LeftOut::default());
    assert_eq!(next_start(&dir, false).adapters, [key(&c[0])], "still left out without them");

    let explicit = Startup::default();
    explicit.track(&dir, &Preference::Auto, true);
    explicit.picked(&AdapterKey::of(&c[0]), &c[0].name, true);
    explicit.presented();
    assert_eq!(next_start(&dir, false), LeftOut::default(), "a new driver shows the window");
}

/// A damaged record, a file that can't be opened and one another starting copy of the app holds
/// are ignored: the start goes on with nothing left out.
#[test]
fn a_damaged_or_unreadable_start_file_is_ignored() {
    let dir = start_dir("damaged");
    std::fs::create_dir_all(&dir).unwrap();
    let damaged: [&[u8]; 9] = [
        b"",
        b"{",
        b"[]",
        b"null",
        b"{\"version\":1}",
        b"{\"starting\":{}}",
        b"\xef\xbb\xbf\0",
        b"\xff\xfe{",
        &[b' '; START_FILE_LIMIT as usize + 1],
    ];
    for text in damaged {
        std::fs::write(dir.join(START_FILE), text).unwrap();
        assert_eq!(next_start(&dir, false), LeftOut::default(), "{:?}", String::from_utf8_lossy(&text[..text.len().min(20)]));
    }

    // Another copy of the app is starting: this start neither reads nor writes the file.
    let c = issue_2243();
    let starting = Startup::default();
    starting.track(&dir, &Preference::Auto, false);
    starting.picked(&AdapterKey::of(&c[0]), &c[0].name, true);
    assert_eq!(next_start(&dir, false), LeftOut::default());
    drop(starting);
    assert_eq!(next_start(&dir, false).adapters, [key(&c[0])]);

    // A folder in the file's place.
    std::fs::remove_file(dir.join(START_FILE)).unwrap();
    std::fs::create_dir_all(dir.join(START_FILE)).unwrap();
    assert_eq!(next_start(&dir, false), LeftOut::default());
}

#[test]
fn saved_or_named_adapter_prefers_an_eligible_exact_key_to_a_wildcard_driver() {
    let mut saved = pci_gpu("Radeon RX 6800", Backend::Vulkan, DeviceType::DiscreteGpu, (0x1002, 0x73bf));
    saved.driver = "RADV".into();
    let wildcard = Candidate { driver: String::new(), features: saved.features + 1, ..saved.clone() };
    let key = AdapterKey::of(&saved);
    let preference = Preference::Adapter(key.clone());
    let all = [saved.clone(), wildcard.clone()];
    assert!(key.matches(&wildcard), "the pinned SDK accepts the empty driver as a wildcard");
    assert_eq!(selected(&all, &preference, &[], None, None, &[]), Some(0), "the more capable wildcard does not replace an exact saved match");
    assert_eq!(selected(&all, &Preference::Auto, &[], None, Some("Radeon RX"), &[]), Some(0), "the name override uses that exact entry");
    assert_eq!(selected(&all, &preference, &[], None, None, &[adapter_fingerprint(&key)]), Some(1), "a restart exclusion still wins");

    let legacy = Preference::Adapter(AdapterKey { driver: String::new(), ..AdapterKey::of(&saved) });
    assert_eq!(selected(std::slice::from_ref(&saved), &legacy, &[], None, None, &[]), Some(0), "older keys still use the shared fallback");
    let unavailable = [Candidate { usable: false, ..saved }, wildcard];
    assert_eq!(selected(&unavailable, &preference, &[], None, None, &[]), Some(1), "an exact key cannot bypass eligibility");
}

#[test]
fn crashes_are_forgotten_in_another_version_or_under_another_preference() {
    let actual = AdapterKey::of(&ryzen_desktop()[0]);
    let preference = Preference::Adapter(actual.clone());
    let (mut record, crash) = StartRecord::begin(None, "0.9.0", &preference);
    assert_eq!(crash, None);
    record.picked(&actual, "GPU", true);
    let (record, crash) = StartRecord::begin(Some(record), "0.9.0", &preference);
    assert_eq!(crash, Some(Crash::Adapter { key: adapter_fingerprint(&actual), name: "GPU".into() }));
    assert_eq!(record.left_out(None, &Preference::Auto, false).adapters, [adapter_fingerprint(&actual)]);
    assert_eq!(StartRecord::parse(&record.to_json()), Some(record.clone()));
    assert!(StartRecord::begin(Some(record.clone()), "0.9.1", &preference).0.crashed.is_empty());
    for other in [
        Preference::Auto,
        Preference::LowPower,
        Preference::Software,
        Preference::Adapter(AdapterKey { backend: "dx12".into(), ..actual.clone() }),
        Preference::Adapter(AdapterKey { pci_bus_id: "other bus".into(), ..actual.clone() }),
        Preference::Adapter(AdapterKey { driver: "other driver".into(), ..actual.clone() }),
    ] {
        let (changed, crash) = StartRecord::begin(Some(record.clone()), "0.9.0", &other);
        assert_eq!(crash, None);
        assert!(changed.crashed.is_empty(), "{other:?}");
    }
    let mut record = record;
    for n in 0..CRASHED_LIMIT + 4 {
        let adapter = AdapterKey { device: n as u32, ..actual.clone() };
        for _ in 0..2 {
            record.picked(&adapter, "GPU", true);
            record = StartRecord::begin(Some(record), "0.9.0", &preference).0;
        }
    }
    assert_eq!(record.crashed.len(), CRASHED_LIMIT);
    assert_eq!(record.crashed.last().map(|c| &c.key), Some(&adapter_fingerprint(&AdapterKey { device: 19, ..actual.clone() })));
}

/// `u32::from_str_radix` accepts a leading `+`; a device id with one is not a PCI id.
#[test]
fn pci_ids_reject_a_sign_in_the_hex_digits() {
    assert_eq!(pci_ids("PCI\\VEN_+10DE&DEV_2204"), None);
    assert_eq!(pci_ids("PCI\\VEN_10DE&DEV_+2204"), None);
}

/// #9183: a Mac lists one adapter. A start ended from outside before its first frame left it
/// recorded as crashed, and the next start left it out and had nothing to draw on. It is tried
/// again when nothing else is left; an adapter a restart left out after it failed stays out, and
/// with another adapter to try, the one that crashed is still left out.
#[test]
fn an_adapter_that_crashed_an_earlier_start_is_tried_again_when_no_other_is_left() {
    let mac = [gpu("Apple M6", Backend::Metal, DeviceType::IntegratedGpu)];
    let crashed = vec![key(&mac[0])];
    let (index, _, retried) = selected_with(&mac, &Preference::Auto, (None, None), &[], None, &[], &crashed);
    assert_eq!((index, retried), (Some(0), true));
    let (index, _, retried) = selected_with(&mac, &Preference::Auto, (None, None), &[], None, &crashed, &crashed);
    assert_eq!((index, retried), (None, false), "a failure in this restart chain is never retried");
    let two = [mac[0].clone(), gpu("llvmpipe", Backend::Gl, DeviceType::Cpu)];
    let (index, _, retried) = selected_with(&two, &Preference::Auto, (None, None), &[], None, &[], &crashed);
    assert_eq!((index, retried), (Some(1), false));
}

#[test]
fn crash_and_restart_keys_do_not_cross_backend_bus_or_driver_identity() {
    let mut candidates = ryzen_desktop();
    candidates[0].pci_bus_id = "0000:01:00.0".into();
    candidates[0].driver = "driver one".into();
    let original = candidates[0].clone();
    let other_bus = Candidate { pci_bus_id: "0000:02:00.0".into(), ..original.clone() };
    let other_driver = Candidate { driver: "driver two".into(), ..original.clone() };
    let other_backend = Candidate { backend: Backend::Dx12, ..original.clone() };
    let all = [original.clone(), other_bus, other_driver, other_backend];
    let crashed = [key(&original)];
    assert!(excluded(&all, 0, &crashed));
    for i in 1..all.len() {
        assert!(!excluded(&all, i, &crashed), "full key {i} is different");
    }
    let full = AdapterKey::of(&original);
    assert_ne!(adapter_fingerprint(&full), full.to_string(), "Display is only a human label");
    let roundtrip = parse_skip(&encode_skip(&crashed));
    assert_eq!(roundtrip, crashed);
}

#[test]
fn legacy_start_records_reset_without_poisoning_structured_preferences() {
    let legacy = serde_json::json!({"version":"v", "gpuPreference":"automatic", "gpuBackend":"vulkan",
        "crashed":[{"key":"Vulkan:10de:2204","name":"GPU"}], "listingCrashed":true,
        "starting":{"adapter":{"key":"Vulkan:10de:2204","name":"GPU"},"native":true}});
    assert_eq!(StartRecord::parse(&legacy.to_string()), None, "lossy legacy crash identity is reset, not applied to a new structured preference");
    let (record, crash) = StartRecord::begin(None, "v", &Preference::Auto);
    assert_eq!(crash, None);
    assert!(record.crashed.is_empty());
    assert_eq!(record.preference, preference_fingerprint(&Preference::Auto));
    assert_eq!(StartRecord::parse(&record.to_json()), Some(record));
}

#[test]
fn excluding_a_corrected_driver_never_resurrects_its_stale_sibling() {
    let old = Candidate { driver: "AMD proprietary driver".into(), features: 60, ..ryzen_desktop()[1].clone() };
    let newer = Candidate { pci_bus_id: "0000:03:00.0".into(), features: 68, ..old.clone() };
    let dx12 = Candidate { backend: Backend::Dx12, ..newer.clone() };
    let other_driver = Candidate { driver: "Mesa alternate".into(), ..newer.clone() };
    let all = [old.clone(), newer.clone(), dx12, other_driver];
    let mut policy = all.clone();
    apply_shared_eligibility(&mut policy);
    assert_eq!(policy.iter().map(|c| c.usable).collect::<Vec<_>>(), [false, true, true, true]);
    assert_ne!(key(&old), key(&newer), "a missing bus and a reported bus are different crash identities");
    assert_eq!(selected(&all, &Preference::Adapter(AdapterKey::of(&newer)), &[], None, None, &[]), Some(1));
    for (skip, crashed) in [(vec![key(&newer)], vec![]), (vec![], vec![key(&newer)])] {
        let (index, _, retried) = selected_with(&all, &Preference::Auto, (None, None), &[], None, &skip, &crashed);
        assert!(matches!(index, Some(2 | 3)), "neither exclusion route resurrects stale Vulkan");
        assert!(!retried, "the other backend and independent driver remain available");
    }
    let only_duplicates = [old, newer.clone()];
    let (_, _, retried) = selected_with(&only_duplicates, &Preference::Auto, (None, None), &[], None, &[], &[key(&newer)]);
    assert!(retried, "historical crash retry still permits the corrected adapter when no alternative remains");
    assert_eq!(selected(&only_duplicates, &Preference::Auto, &[], None, None, &[key(&newer)]), None, "restart exclusions are never retried");
}

#[test]
fn preferences_inventory_marks_shared_unsafe_and_unpresentable_entries_unavailable() {
    let unsafe_vulkan =
        Candidate { driver: "Intel Windows".into(), ..pci_gpu("Intel UHD 630", Backend::Vulkan, DeviceType::IntegratedGpu, (0x8086, 0x3e91)) };
    let dx12 = Candidate { backend: Backend::Dx12, ..unsafe_vulkan.clone() };
    let valid = ryzen_desktop()[0].clone();
    let hidden = Candidate { usable: false, ..valid.clone() };
    for all in [vec![unsafe_vulkan.clone(), valid.clone()], vec![unsafe_vulkan, dx12, valid, hidden]] {
        let mut policy = all.clone();
        apply_shared_eligibility(&mut policy);
        assert!(!policy[0].usable, "surface support alone does not make unsafe Intel Vulkan eligible");
        assert!(policy[1].usable);
        for (actual, shown) in all.iter().zip(&policy) {
            assert_eq!(AdapterKey::of(actual), AdapterKey::of(shown), "full identity is retained for missing/disabled choice display");
            if !actual.usable {
                assert!(!shown.usable, "shared eligibility never overrides surface rejection");
            }
        }
    }
}

#[test]
fn oversized_complete_identities_fit_and_roundtrip_the_recovery_record() {
    let huge = "\u{0001}é".repeat(30_000);
    let actual =
        AdapterKey { name: huge.clone(), backend: "vulkan".into(), vendor: 0x10de, device: 0x2204, pci_bus_id: huge.clone(), driver: huge.clone() };
    let preference = Preference::Adapter(actual.clone());
    let (mut record, _) = StartRecord::begin(None, &huge, &preference);
    for device in 0..CRASHED_LIMIT as u32 {
        record.picked(&AdapterKey { device, ..actual.clone() }, &huge, true);
        record = StartRecord::begin(Some(record), &huge, &preference).0;
    }
    record.picked(&actual, &huge, true);
    let text = record.to_json();
    assert!(text.len() < START_FILE_LIMIT as usize, "the whole record, not just its labels, fits the reader: {}", text.len());
    assert_eq!(StartRecord::parse(&text), Some(record.clone()));
    assert_eq!(record.crashed.len(), CRASHED_LIMIT);
    assert!(record.crashed.iter().all(|r| r.name.len() <= 128));
    let (restarted, crash) = StartRecord::begin(StartRecord::parse(&text), &huge, &preference);
    assert!(matches!(crash, Some(Crash::Adapter { ref key, .. }) if *key == adapter_fingerprint(&actual)));
    assert!(restarted.left_out(None, &Preference::Auto, false).adapters.contains(&adapter_fingerprint(&actual)));
    let other = Preference::Adapter(AdapterKey { driver: format!("{huge}x"), ..actual.clone() });
    let (changed, crash) = StartRecord::begin(Some(record), &huge, &other);
    assert_eq!(crash, None, "a change beyond the bounded human label resets the complete preference scope");
    assert!(changed.crashed.is_empty());

    let small = AdapterKey::of(&ryzen_desktop()[0]);
    let schema2 = serde_json::json!({
        "schema": 2, "version": "v", "gpuPreference": Preference::Adapter(small.clone()),
        "crashed": [{"key": small, "name": "GPU"}], "listingCrashed": false,
        "starting": {"adapter": {"key": small, "name": "GPU"}, "native": true}
    });
    let migrated = StartRecord::parse(&schema2.to_string()).unwrap();
    assert_eq!(migrated.preference, preference_fingerprint(&Preference::Adapter(small.clone())));
    assert_eq!(migrated.crashed[0].key, adapter_fingerprint(&small));
    assert_eq!(StartRecord::parse(&migrated.to_json()), Some(migrated));
    let old_skip = serde_json::json!([small]).to_string();
    assert_eq!(parse_skip(&old_skip), [adapter_fingerprint(&small)], "old structured restart arrays retain their identity");
}

/// Recovery power overrides must not initialize a saved API that they will never select.
#[test]
fn power_overrides_bypass_saved_api_enumeration_without_disabling_recovery() {
    let saved = Preference::Adapter(AdapterKey { backend: "vulkan".into(), name: "Saved GPU".into(), ..Default::default() });
    let power = (Some(PowerPreference::LowPower), None);
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &saved, (None, None), None, ListingRecovery::Normal, || false),
        Backends::DX12 | Backends::VULKAN
    );
    assert_eq!(instance_backends(Backends::PRIMARY, true, &saved, power, None, ListingRecovery::Normal, || false), Backends::DX12);
    let saved_gl = Preference::Adapter(AdapterKey { backend: "gl".into(), name: "Saved GL".into(), ..Default::default() });
    assert_eq!(instance_backends(Backends::PRIMARY, true, &saved_gl, power, None, ListingRecovery::Normal, || false), Backends::DX12);
    assert_eq!(instance_backends(Backends::PRIMARY, true, &saved_gl, power, None, ListingRecovery::Normal, || true), Backends::DX12 | Backends::GL);
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &saved, power, Some(Backends::VULKAN), ListingRecovery::Normal, || panic!(
            "override needs no probe"
        )),
        Backends::VULKAN
    );
    assert_eq!(
        instance_backends(Backends::METAL, false, &saved, (None, None), None, ListingRecovery::Normal, || panic!("not Windows")),
        Backends::METAL
    );
}

#[test]
fn named_adapter_override_uses_vulkan_only_with_an_explicit_backend() {
    let saved = Preference::Adapter(AdapterKey { backend: "vulkan".into(), name: "Saved GPU".into(), ..Default::default() });
    let named = (None, Some("Other GPU"));
    assert_eq!(instance_backends(Backends::PRIMARY, true, &saved, named, None, ListingRecovery::Normal, || true), Backends::DX12 | Backends::GL);
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &Preference::Auto, named, None, ListingRecovery::Normal, || true),
        Backends::DX12 | Backends::GL
    );
    let named_with_power = (Some(PowerPreference::HighPerformance), named.1);
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &saved, named_with_power, None, ListingRecovery::Normal, || true),
        Backends::DX12 | Backends::GL
    );
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &saved, named, Some(Backends::VULKAN), ListingRecovery::Normal, || panic!(
            "override needs no probe"
        )),
        Backends::VULKAN
    );
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &saved, named, Some(Backends::DX12), ListingRecovery::Normal, || panic!(
            "override needs no probe"
        )),
        Backends::DX12
    );
    assert_eq!(
        instance_backends(Backends::PRIMARY, true, &saved, (None, Some("")), None, ListingRecovery::Normal, || false),
        Backends::DX12 | Backends::VULKAN
    );
}
