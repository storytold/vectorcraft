//! Linux: Preferences › Performance › Linux Display Server › X11 opens the window through XWayland
//! on a Wayland session, where dropped files arrive (winit 0.30 has no Wayland drag and drop,
//! #1151). Automatic and X11 (XWayland) When a Pen Is Attached do so only when a pen is attached
//! as the app starts, as PhotoCraft does: winit 0.30 doesn't bind the Wayland tablet protocol, so
//! on native Wayland the app reads the pen itself where the compositor offers that protocol
//! (`tablet::start_wayland`), and otherwise the pen moves only the compositor's cursor; XWayland
//! hands the pen to X11 windows as a pointer (#2028, #4967). `VECTORCRAFT_NATIVE_WAYLAND=1` keeps a
//! pen's window on Wayland unless the X11 preference is selected. Only when XWayland can run the
//! window: an X display is set and the X11 libraries winit loads at runtime are installed.
//! Otherwise the window opens on Wayland,
//! so a missing library never keeps the app from starting.
//!
//! The library check comes from PhotoCraft's `linux_libs.rs`: no `dlopen` (that needs `unsafe`),
//! just the dynamic linker's cache (`ldconfig -p`) and the usual library directories. The pen
//! check comes from PhotoCraft's `tablet.rs`: the input devices the kernel lists in
//! `/proc/bus/input/devices`.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What winit 0.30 `dlopen`s for an X11 window: x11-dl opens Xlib, Xlib-xcb, Xcursor and XInput2,
/// x11rb opens libxcb, and xkbcommon-dl opens xkbcommon and xkbcommon-x11.
const X11_LIBS: &[&str] =
    &["libX11.so.6", "libX11-xcb.so.1", "libxcb.so.1", "libXcursor.so.1", "libXi.so.6", "libxkbcommon.so.0", "libxkbcommon-x11.so.0"];

/// What the pen check found: the name of the first pen, `None` when there is none, or why the
/// device list could not be read.
pub type PenProbe = Result<Option<String>, String>;

/// Where the window opens, and why, as [`choose`] decides it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Not a Wayland session: the window opens where winit opens it.
    NotWayland,
    /// XWayland, because Linux Display Server is X11 (XWayland).
    Chosen,
    /// XWayland, because the pen of this name is attached.
    Pen(String),
    /// Wayland: the session has no X display (`DISPLAY` is unset, as in the Flatpak on a Wayland
    /// session), so XWayland can't be used. `x11` is whether X11 (XWayland) was chosen.
    NoXDisplay { x11: bool },
    /// Wayland: `VECTORCRAFT_NATIVE_WAYLAND` keeps the window there.
    NativeWayland,
    /// Wayland: no pen is attached.
    NoPen,
    /// Wayland: the input devices could not be listed, for this reason.
    NoDeviceList(String),
}

impl Choice {
    /// Whether the window opens through XWayland.
    pub fn xwayland(&self) -> bool {
        matches!(self, Self::Chosen | Self::Pen(_))
    }
}

/// Where the saved `linuxDisplayServer` and the environment open the window: XWayland for `x11`
/// chosen, or for any other choice (`automatic`, `x11WithPen`, none saved) with `pen` finding a pen
/// and `VECTORCRAFT_NATIVE_WAYLAND` unset (or `0`), on a Wayland session (winit picks Wayland
/// whenever `WAYLAND_DISPLAY` or `WAYLAND_SOCKET` is set) with an X display to open. `pen` runs
/// only after the other checks.
pub fn choose(pref: Option<&str>, var: impl Fn(&str) -> Option<OsString>, pen: impl FnOnce() -> PenProbe) -> Choice {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    if !set("WAYLAND_DISPLAY") && !set("WAYLAND_SOCKET") {
        return Choice::NotWayland;
    }
    let x11 = pref == Some("x11");
    if !set("DISPLAY") {
        return Choice::NoXDisplay { x11 };
    }
    if x11 {
        return Choice::Chosen;
    }
    if var("VECTORCRAFT_NATIVE_WAYLAND").is_some_and(|v| !v.is_empty() && v != "0") {
        return Choice::NativeWayland;
    }
    match pen() {
        Ok(Some(name)) => Choice::Pen(name),
        Ok(None) => Choice::NoPen,
        Err(e) => Choice::NoDeviceList(e),
    }
}

/// `BTN_TOOL_PEN` (linux/input-event-codes.h): the key that a pen tablet's stylus, a pen display's
/// pen or a pen-enabled touchscreen's pen reports.
const BTN_TOOL_PEN: u32 = 0x140;
/// `ABS_X` and `ABS_Y` (linux/input-event-codes.h): the absolute axes every pen reports.
const ABS_X: u32 = 0x00;
const ABS_Y: u32 = 0x01;

/// The pen attached, from `/proc/bus/input/devices`, or why that file could not be read.
pub fn pen_attached() -> PenProbe {
    std::fs::read_to_string("/proc/bus/input/devices").map(|devices| find_pen(&devices)).map_err(|e| format!("/proc/bus/input/devices: {e}"))
}

/// Is a pen among the input devices `/proc/bus/input/devices` lists?
#[cfg(test)]
fn has_pen(devices: &str) -> bool {
    find_pen(devices).is_some()
}

/// The name of the first pen among the input devices `/proc/bus/input/devices` lists (its
/// `N: Name=` line without the quotes, empty when it has none). A pen is a device whose
/// `B: KEY=` bitmap has `BTN_TOOL_PEN` and whose `B: ABS=` bitmap has `ABS_X` and `ABS_Y`, as
/// libinput asks of a tablet tool. A virtual keyboard made with uinput can claim every key code,
/// `BTN_TOOL_PEN` included, but has no absolute axes.
fn find_pen(devices: &str) -> Option<String> {
    devices.split("\n\n").find_map(|device| {
        let field = |name: &str| device.lines().find_map(|l| l.strip_prefix(name));
        let pen = field("B: KEY=").is_some_and(|keys| bit_set(keys, BTN_TOOL_PEN))
            && field("B: ABS=").is_some_and(|axes| bit_set(axes, ABS_X) && bit_set(axes, ABS_Y));
        pen.then(|| field("N: Name=").map_or_else(String::new, |n| n.trim().trim_matches('"').to_string()))
    })
}

/// Bit `bit` of a `/proc/bus/input/devices` bitmap: hex words of the kernel's `long`, most
/// significant first. Short or malformed bitmaps have no bits set.
fn bit_set(bitmap: &str, bit: u32) -> bool {
    let bits = usize::BITS;
    let word = usize::try_from(bit / bits).unwrap_or(usize::MAX);
    bitmap.split_whitespace().rev().nth(word).and_then(|w| u64::from_str_radix(w, 16).ok()).is_some_and(|w| (w >> (bit % bits)) & 1 == 1)
}

/// Are all the libraries an X11 window needs found on this system? Libraries the check can't find
/// count as missing.
pub fn x11_libraries_found() -> bool {
    let cache = read_ldconfig();
    let dirs = search_dirs(std::env::var("LD_LIBRARY_PATH").ok().as_deref());
    X11_LIBS
        .iter()
        .all(|lib| cache.as_deref().is_some_and(|out| ldconfig_has(out, lib, ldconfig_arch_tag())) || dirs.iter().any(|d| d.join(lib).exists()))
}

/// The `ldconfig -p` architecture tag for this build, when it's one we can tell apart from a
/// 32-bit library of the same name (`libc6,x86-64` vs plain `libc6` for i386).
fn ldconfig_arch_tag() -> Option<&'static str> {
    if cfg!(target_arch = "x86_64") {
        Some("x86-64")
    } else if cfg!(target_arch = "aarch64") {
        Some("AArch64")
    } else {
        None
    }
}

/// Does `ldconfig -p` output list `soname` for our architecture? Lines look like
/// `\tlibxkbcommon-x11.so.0 (libc6,x86-64) => /lib/x86_64-linux-gnu/libxkbcommon-x11.so.0`.
fn ldconfig_has(output: &str, soname: &str, arch_tag: Option<&str>) -> bool {
    output.lines().any(|line| {
        let Some((name, rest)) = line.trim_start().split_once(' ') else { return false };
        if name != soname {
            return false;
        }
        match arch_tag {
            None => true,
            Some(tag) => {
                let flags = rest.split_once('(').and_then(|(_, r)| r.split_once(')')).map_or("", |(f, _)| f);
                flags.split(',').any(|f| f.trim() == tag)
            }
        }
    })
}

/// `ldconfig -p`, from the usual locations (`/sbin` isn't on a normal user's PATH on Debian). A
/// real listing starts with "N libs found in cache".
fn read_ldconfig() -> Option<String> {
    ["/sbin/ldconfig", "/usr/sbin/ldconfig", "ldconfig"].into_iter().find_map(|cmd| {
        let out = std::process::Command::new(cmd).arg("-p").output().ok().filter(|out| out.status.success())?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines().next().is_some_and(|l| l.contains("libs found in cache")).then_some(text)
    })
}

/// Library directories to search: `LD_LIBRARY_PATH`, then the usual system and Flatpak paths.
fn search_dirs(ld_library_path: Option<&str>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = ld_library_path.unwrap_or("").split(':').filter(|d| !d.is_empty()).map(PathBuf::from).collect();
    let triplet = if cfg!(target_arch = "aarch64") {
        "aarch64-linux-gnu"
    } else if cfg!(target_arch = "riscv64") {
        "riscv64-linux-gnu"
    } else {
        "x86_64-linux-gnu"
    };
    dirs.extend(["/app/lib", "/usr/local/lib", "/usr/lib64", "/lib64", "/usr/lib", "/lib"].map(PathBuf::from));
    dirs.push(Path::new("/usr/lib").join(triplet));
    dirs.push(Path::new("/lib").join(triplet));
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| pairs.iter().find(|(name, _)| *name == k).map(|(_, v)| OsString::from(v))
    }

    fn no_probe() -> bool {
        panic!("the pen check ran")
    }

    /// [`choose`] as a yes or no, with a pen check that finds a pen or none.
    fn wanted(pref: Option<&str>, var: impl Fn(&str) -> Option<OsString>, pen: impl FnOnce() -> bool) -> bool {
        choose(pref, var, || Ok(pen().then(|| "Pen".to_string()))).xwayland()
    }

    #[test]
    fn xwayland_only_when_chosen_on_wayland_with_an_x_display() {
        let wayland = env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")]);
        assert!(wanted(Some("x11"), &wayland, no_probe));
        assert!(wanted(Some("x11"), env(&[("WAYLAND_SOCKET", "3"), ("DISPLAY", ":0")]), no_probe));
        assert!(!wanted(Some("automatic"), &wayland, || false));
        assert!(!wanted(None, &wayland, || false));
        // An X11 session already opens on X11; without an X display there is no XWayland to use.
        assert!(!wanted(Some("x11"), env(&[("DISPLAY", ":0")]), no_probe));
        assert!(!wanted(Some("x11"), env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", "")]), no_probe));
        assert!(!wanted(Some("x11"), env(&[("WAYLAND_DISPLAY", "wayland-0")]), no_probe));
    }

    /// Automatic and X11 (XWayland) When a Pen Is Attached (#2028, #4967): XWayland on a Wayland
    /// session with an X display when a pen is found, where the pen reaches the window, the
    /// session's own display server otherwise. The pen check runs only on such a session, and
    /// `VECTORCRAFT_NATIVE_WAYLAND` keeps Wayland.
    #[test]
    fn a_pen_opens_xwayland_unless_native_wayland_is_asked_for() {
        let wayland = env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")]);
        let native = env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0"), ("VECTORCRAFT_NATIVE_WAYLAND", "1")]);
        let not_native = env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0"), ("VECTORCRAFT_NATIVE_WAYLAND", "0")]);
        for pref in [Some("automatic"), None, Some("x11WithPen")] {
            assert!(wanted(pref, &wayland, || true), "{pref:?}");
            assert!(wanted(pref, env(&[("WAYLAND_SOCKET", "3"), ("DISPLAY", ":0")]), || true), "{pref:?}");
            assert!(!wanted(pref, &wayland, || false), "{pref:?}");
            assert!(!wanted(pref, env(&[("DISPLAY", ":0")]), no_probe), "{pref:?}");
            assert!(!wanted(pref, env(&[("WAYLAND_DISPLAY", "wayland-0")]), no_probe), "{pref:?}");
            assert!(!wanted(pref, env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", "")]), no_probe), "{pref:?}");
            assert!(!wanted(pref, &native, no_probe), "{pref:?}");
            assert!(wanted(pref, &not_native, || true), "{pref:?}");
        }
        // The X11 choice opens XWayland with or without a pen; the opt-out is for the pen only.
        assert!(wanted(Some("x11"), &native, no_probe));
    }

    /// #5622: the choice names why the window stays on Wayland, where only the tablet protocol reads the pen,
    /// so that the log tells a missing X display (the Flatpak on a Wayland session) from a pen
    /// that is not listed or a device list that can't be read.
    #[test]
    fn the_choice_says_why_the_window_stays_on_wayland() {
        let wayland = env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")]);
        let no_x = env(&[("WAYLAND_DISPLAY", "wayland-0")]);
        let native = env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0"), ("VECTORCRAFT_NATIVE_WAYLAND", "1")]);
        let pen = || Ok(Some("ELAN9008:00 04F3:2C82 Stylus".to_string()));
        let never = || -> PenProbe { panic!("the pen check ran") };
        assert_eq!(choose(None, env(&[("DISPLAY", ":0")]), never), Choice::NotWayland);
        assert_eq!(choose(None, &no_x, never), Choice::NoXDisplay { x11: false });
        assert_eq!(choose(Some("x11"), &no_x, never), Choice::NoXDisplay { x11: true });
        assert_eq!(choose(Some("x11"), &wayland, never), Choice::Chosen);
        assert_eq!(choose(Some("automatic"), &native, never), Choice::NativeWayland);
        assert_eq!(choose(Some("automatic"), &wayland, pen), Choice::Pen("ELAN9008:00 04F3:2C82 Stylus".to_string()));
        assert_eq!(choose(Some("x11WithPen"), &wayland, || Ok(None)), Choice::NoPen);
        let unreadable = choose(None, &wayland, || Err("/proc/bus/input/devices: Permission denied".to_string()));
        assert_eq!(unreadable, Choice::NoDeviceList("/proc/bus/input/devices: Permission denied".to_string()));
        for stays in [Choice::NotWayland, Choice::NoXDisplay { x11: true }, Choice::NativeWayland, Choice::NoPen, unreadable] {
            assert!(!stays.xwayland(), "{stays:?}");
        }
        assert!(Choice::Chosen.xwayland() && Choice::Pen(String::new()).xwayland());
    }

    /// The pen check names the pen it found, for the log.
    #[test]
    fn the_pen_check_names_the_pen() {
        assert_eq!(find_pen(WITH_PEN).as_deref(), Some("Wacom Intuos Pro M Pen"));
        let without = WITH_PEN.split("\n\n").take(2).collect::<Vec<_>>().join("\n\n");
        assert_eq!(find_pen(&without), None);
        assert_eq!(find_pen("B: KEY=1c03 0 0 0 0 0\nB: ABS=3\n").as_deref(), Some(""), "a pen without a name line");
    }

    /// `/proc/bus/input/devices` of a laptop with a Wacom Intuos Pro attached (64-bit longs: the
    /// pen's `KEY=1c03 0 0 0 0 0` has bit 0x140, `BTN_TOOL_PEN`), from PhotoCraft's tests.
    const WITH_PEN: &str = "I: Bus=0011 Vendor=0001 Product=0001 Version=ab83\n\
        N: Name=\"AT Translated Set 2 keyboard\"\n\
        H: Handlers=sysrq kbd event3 leds\n\
        B: KEY=402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe\n\
        \n\
        I: Bus=0018 Vendor=06cb Product=ce26 Version=0100\n\
        N: Name=\"SYNA2B33:00 06CB:CE26 Touchpad\"\n\
        H: Handlers=mouse1 event7\n\
        B: KEY=e520 10000 0 0 0 0\n\
        B: ABS=2e0800000000003\n\
        \n\
        I: Bus=0003 Vendor=056a Product=0357 Version=0110\n\
        N: Name=\"Wacom Intuos Pro M Pen\"\n\
        H: Handlers=mouse2 event10\n\
        B: KEY=1c03 0 0 0 0 0\n\
        B: ABS=1000f000003\n";

    /// A uinput virtual keyboard that claims every key code, `BTN_TOOL_PEN` included, and has no
    /// absolute axes (`EV=20013`, no `B: ABS=` line), from PhotoCraft's tests.
    const VIRTUAL_KEYBOARD: &str = "I: Bus=0003 Vendor=1234 Product=5678 Version=0111\n\
        N: Name=\"Virtual Keyboard\"\n\
        H: Handlers=sysrq rfkill kbd event256 leds \n\
        B: EV=20013\n\
        B: KEY=ffffffffff 0 7ffffff000301ff 1000f7fffffff 7fe001fffff000f 7ffffffffffffff ffffffff0003fdff 7fff8fff00ff03ff 1ffffffffffff07 ffffffffffffffff ffffffffffefffff fffffffffffffffe\n";

    #[test]
    fn a_pen_is_a_device_with_btn_tool_pen_and_absolute_axes() {
        assert!(has_pen(WITH_PEN));
        let without = WITH_PEN.split("\n\n").take(2).collect::<Vec<_>>().join("\n\n");
        assert!(!has_pen(&without), "a touchpad's BTN_TOOL_FINGER (0x145) is not a pen");
        // A pen display reports the pen with its own axes.
        assert!(has_pen("N: Name=\"Wacom One Pen\"\nB: KEY=1c03 0 0 0 0 0\nB: ABS=3\n"));
        // Axes without ABS_X or ABS_Y, or no axes at all, are no pen.
        assert!(!has_pen("B: KEY=1c03 0 0 0 0 0\nB: ABS=1000f000002\n"));
        assert!(!has_pen("B: KEY=1c03 0 0 0 0 0\nB: ABS=1000f000001\n"));
        let pen_without_axes = WITH_PEN.lines().filter(|l| !l.starts_with("B: ABS=1000f")).collect::<Vec<_>>().join("\n");
        assert!(!has_pen(&pen_without_axes));
        // The virtual keyboard claims the key but is no pen, and a real pen beside it is still found.
        assert!(VIRTUAL_KEYBOARD.lines().find_map(|l| l.strip_prefix("B: KEY=")).is_some_and(|k| bit_set(k, BTN_TOOL_PEN)));
        assert!(!has_pen(VIRTUAL_KEYBOARD));
        assert!(has_pen(&format!("{VIRTUAL_KEYBOARD}\n{WITH_PEN}")));
        // Short or malformed bitmaps are no pen, never a panic.
        for keys in ["", "B: KEY=", "B: KEY=1", "B: KEY=zz 0 0 0 0 0", "B: KEY=ffffffffffffffffff 0 0 0 0 0", "B: KEY=0 0 0 0 0 0 0 0"] {
            assert!(!has_pen(&format!("{keys}\nB: ABS=3")), "{keys:?}");
        }
        for abs in ["B: ABS=", "B: ABS=zz", "B: ABS=ffffffffffffffffff", "B: ABS=0 0"] {
            assert!(!has_pen(&format!("B: KEY=1c03 0 0 0 0 0\n{abs}")), "{abs:?}");
        }
    }

    #[test]
    fn ldconfig_parsing_matches_name_and_architecture() {
        let cache = "12 libs found in cache `/etc/ld.so.cache'\n\
            \tlibX11.so.6 (libc6,x86-64) => /lib/x86_64-linux-gnu/libX11.so.6\n\
            \tlibxkbcommon-x11.so.0 (libc6) => /lib/i386-linux-gnu/libxkbcommon-x11.so.0\n";
        assert!(ldconfig_has(cache, "libX11.so.6", Some("x86-64")));
        assert!(!ldconfig_has(cache, "libX11.so.6", Some("AArch64")));
        // Only the 32-bit build is installed: doesn't count for a 64-bit app.
        assert!(!ldconfig_has(cache, "libxkbcommon-x11.so.0", Some("x86-64")));
        assert!(ldconfig_has(cache, "libxkbcommon-x11.so.0", None));
        assert!(!ldconfig_has(cache, "libX11.so", None));
    }
}
