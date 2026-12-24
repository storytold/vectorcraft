//! Linux Wayland: tell winit where the cursor theme is (#2450).
//!
//! Without the cursor-shape protocol (GNOME 46 and others) winit loads the pointer from an Xcursor
//! theme itself. When that lookup finds nothing, no pointer is ever set and the compositor keeps
//! showing its default one, until the canvas hides the system pointer to paint a tool glyph
//! (`CursorIcon::None`). Then the arrow never comes back over the panels and menus. The lookup
//! fails in a Flatpak sandbox (`XCURSOR_PATH` unset, no cursor theme in the runtime) and where the
//! `default` theme is a dangling symlink; the desktop's own setting names a theme that loads.
//!
//! Where no cursor theme can be found at all (KDE or sway without gsettings), the env fix does
//! nothing: [`shell_caps`] leaves out [`Caps::SYSTEM_CURSOR`], and the framework keeps the system
//! pointer and paints no tool cursor beside it (#5311). A compositor with the cursor-shape protocol
//! (`wp_cursor_shape_manager_v1`, Hyprland and others) draws the pointer itself, so winit needs no
//! theme there and the tool cursors stay (#11557).
//!
//! This reads the desktop's cursor theme and size and sets what the user left unset, once, before
//! any thread starts and before the window opens.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use craft::host::target::Caps;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Where a Flatpak sandbox mounts the host's cursor themes (user and system).
const FLATPAK_HOST_ICONS: [&str; 2] = ["/run/host/user-share/icons", "/run/host/share/icons"];

/// The desktop's cursor settings (GNOME's `org.gnome.desktop.interface`).
#[derive(Debug, Default, PartialEq)]
pub struct DesktopCursor {
    pub theme: Option<String>,
    pub size: Option<u32>,
}

/// The variables to set, given the environment, the host icon folders that exist and the
/// desktop's cursor settings. Empty unless this is a Wayland session; variables the user set
/// stay as they are.
pub fn plan(var: impl Fn(&str) -> Option<OsString>, host_icons: &[&str], desktop: DesktopCursor) -> Vec<(&'static str, OsString)> {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty());
    if !(set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET")) {
        return Vec::new();
    }
    let mut out = Vec::new();
    if !set("XCURSOR_PATH") && !host_icons.is_empty() {
        out.push(("XCURSOR_PATH", OsString::from(host_icons.join(":"))));
    }
    if !set("XCURSOR_THEME")
        && let Some(theme) = desktop.theme.filter(|t| !t.is_empty())
    {
        out.push(("XCURSOR_THEME", OsString::from(theme)));
    }
    if !set("XCURSOR_SIZE")
        && let Some(size) = desktop.size.filter(|s| (1..=512).contains(s))
    {
        out.push(("XCURSOR_SIZE", OsString::from(size.to_string())));
    }
    out
}

/// The names winit's toolkit (smithay-client-toolkit) tries for the arrow pointer: `default` and its
/// alternative names.
const ARROW_NAMES: [&str; 5] = ["default", "left_ptr", "arrow", "top_left_arrow", "left_arrow"];

/// A search-path entry with a leading `~` component replaced by `home`; `None` when it starts
/// with `~` and there is no home folder.
fn expand_home(entry: &str, home: Option<&Path>) -> Option<PathBuf> {
    match Path::new(entry).strip_prefix("~") {
        Ok(rest) => home.map(|h| h.join(rest)),
        Err(_) => Some(PathBuf::from(entry)),
    }
}

/// The folders winit's cursor loader (the `xcursor` crate, 0.3) searches for cursor themes, in its
/// order: `XCURSOR_PATH` when set, else `XDG_DATA_HOME` (as the crate reads it, without `/icons`) or
/// `~/.local/share/icons`, `~/.icons`, `icons` in every `XDG_DATA_DIRS` folder (or
/// `/usr/local/share/icons` and `/usr/share/icons` when it is unset), `/usr/share/pixmaps`,
/// `~/.cursors` and `/usr/share/cursors/xorg-x11`. NixOS keeps its themes in `XDG_DATA_DIRS`
/// folders such as `/run/current-system/sw/share` (#11557).
fn search_dirs(var: &impl Fn(&str) -> Option<OsString>, home: Option<&Path>) -> Vec<PathBuf> {
    let get = |name: &str| var(name).and_then(|v| v.into_string().ok()).filter(|v| !v.is_empty());
    let list = |value: &str| value.split(':').filter(|e| !e.is_empty()).filter_map(|e| expand_home(e, home)).collect::<Vec<_>>();
    if let Some(path) = get("XCURSOR_PATH") {
        return list(&path);
    }
    let mut dirs = Vec::new();
    match get("XDG_DATA_HOME") {
        Some(data_home) => dirs.extend(expand_home(&data_home, home)),
        None => dirs.extend(home.map(|h| h.join(".local/share/icons"))),
    }
    dirs.extend(home.map(|h| h.join(".icons")));
    match get("XDG_DATA_DIRS") {
        Some(data_dirs) => dirs.extend(list(&data_dirs).into_iter().map(|d| d.join("icons"))),
        None => dirs.extend(["/usr/local/share/icons", "/usr/share/icons"].map(PathBuf::from)),
    }
    dirs.push(PathBuf::from("/usr/share/pixmaps"));
    dirs.extend(home.map(|h| h.join(".cursors")));
    dirs.push(PathBuf::from("/usr/share/cursors/xorg-x11"));
    dirs
}

/// The theme an `index.theme` inherits from, read as the `xcursor` crate reads it: the first name
/// after `Inherits=` on a line that starts with `Inherits`.
fn inherits(index: &str) -> Option<String> {
    let separator = |c: &char| c.is_whitespace() || *c == ';' || *c == ',';
    index.lines().find_map(|line| {
        let rest = line.strip_prefix("Inherits")?.trim_start().strip_prefix('=')?;
        let name: String = rest.chars().skip_while(separator).take_while(|c| !separator(c)).collect();
        (!name.is_empty()).then_some(name)
    })
}

/// Can winit's cursor loader load an arrow for the environment's theme (`XCURSOR_THEME`, else
/// `default`)? It can when the theme, or one it inherits from, has an arrow cursor file
/// ([`ARROW_NAMES`]) in its `cursors` folder in one of the [`search_dirs`]. A theme folder whose
/// `index.theme` names no parent inherits from `default`, as in the loader. `read` returns a
/// file's text, `is_file` and `is_dir` tell whether a file or a folder is there.
pub fn theme_usable(
    var: impl Fn(&str) -> Option<OsString>,
    home: Option<&Path>,
    read: impl Fn(&Path) -> Option<String>,
    is_file: impl Fn(&Path) -> bool,
    is_dir: impl Fn(&Path) -> bool,
) -> bool {
    let dirs = search_dirs(&var, home);
    let first = var("XCURSOR_THEME").and_then(|v| v.into_string().ok()).filter(|t| !t.is_empty()).unwrap_or_else(|| "default".into());
    let mut todo = vec![first];
    let mut seen: Vec<String> = Vec::new();
    while let Some(theme) = todo.pop() {
        // Bounded: themes inherit in short chains, and a cycle must end.
        if seen.contains(&theme) || seen.len() >= 16 {
            continue;
        }
        for base in dirs.iter().map(|dir| dir.join(&theme)).filter(|base| is_dir(base)) {
            if ARROW_NAMES.iter().any(|c| is_file(&base.join("cursors").join(c))) {
                return true;
            }
            match read(&base.join("index.theme")).as_deref().and_then(inherits) {
                Some(parent) => todo.push(parent),
                None if theme != "default" => todo.push("default".into()),
                None => {}
            }
        }
        seen.push(theme);
    }
    false
}

/// On this machine, after [`apply`]: is there no cursor theme winit can load? Then, without the
/// cursor-shape protocol, winit never sets a pointer, and a hidden system pointer does not come
/// back (#2450).
pub fn theme_missing() -> bool {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    !theme_usable(
        |n| std::env::var_os(n),
        home.as_deref(),
        |p| match std::fs::read_to_string(p) {
            Ok(text) => Some(text),
            Err(e) => {
                log::debug!("cursor theme: reading a theme file failed: {:?}", e.kind());
                None
            }
        },
        |p| p.is_file(),
        |p| p.is_dir(),
    )
}

/// The shell's capabilities `caps`, without [`Caps::SYSTEM_CURSOR`] when the window opens on
/// Wayland, `theme_missing` finds no cursor theme and `cursor_shape` finds that the compositor does
/// not offer the cursor-shape protocol. The framework then keeps the system pointer and paints no
/// tool cursor beside it (#5311). With the protocol the compositor draws every pointer winit asks
/// for, so the tool cursors stay without a theme (#11557). `theme_missing` runs only on Wayland, and
/// `cursor_shape` only when no theme is found.
pub fn shell_caps(caps: Caps, wayland: bool, theme_missing: impl FnOnce() -> bool, cursor_shape: impl FnOnce() -> bool) -> Caps {
    if !wayland || !theme_missing() {
        return caps;
    }
    if cursor_shape() {
        log::info!("no cursor theme found; the compositor draws pointers through the cursor-shape protocol, so tool cursors stay");
        caps
    } else {
        log::info!("no cursor theme found and no cursor-shape protocol: the system pointer stays and tool cursors are not painted");
        caps.difference(Caps::SYSTEM_CURSOR)
    }
}

/// Can [`compositor_draws_shapes`] open a connection of its own? Not when the session hands the
/// app one inherited socket (`WAYLAND_SOCKET`): connecting takes that socket, and the window could
/// not open on it after the probe closes it.
fn may_probe(var: impl Fn(&str) -> Option<OsString>) -> bool {
    var("WAYLAND_SOCKET").is_none_or(|s| s.is_empty())
}

/// Does the Wayland compositor offer the cursor-shape protocol (`wp_cursor_shape_manager_v1`)? Asked
/// on a connection of its own that is closed again before the window opens; `false` when the
/// compositor can't be reached or the app was given an inherited socket ([`may_probe`]).
#[cfg(target_os = "linux")]
pub fn compositor_draws_shapes() -> bool {
    use wayland_client::Connection;
    use wayland_client::globals::registry_queue_init;
    if !may_probe(|n| std::env::var_os(n)) {
        log::debug!("the compositor's cursor-shape support is not asked: the window needs the inherited WAYLAND_SOCKET");
        return false;
    }
    let listed = Connection::connect_to_env().map_err(|e| format!("no Wayland compositor: {e}")).and_then(|conn| {
        let (globals, _queue) = registry_queue_init::<Registry>(&conn).map_err(|e| e.to_string())?;
        Ok(globals.contents().with_list(|list| list.iter().any(|g| g.interface == "wp_cursor_shape_manager_v1")))
    });
    listed.unwrap_or_else(|why| {
        log::debug!("the compositor's cursor-shape support is unknown: {why}");
        false
    })
}

#[cfg(not(target_os = "linux"))]
pub fn compositor_draws_shapes() -> bool {
    false
}

/// The registry listener for [`compositor_draws_shapes`]; the global list is all it reads.
#[cfg(target_os = "linux")]
struct Registry;

#[cfg(target_os = "linux")]
impl wayland_client::Dispatch<wayland_client::protocol::wl_registry::WlRegistry, wayland_client::globals::GlobalListContents> for Registry {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_registry::WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &wayland_client::globals::GlobalListContents,
        _: &wayland_client::Connection,
        _: &wayland_client::QueueHandle<Self>,
    ) {
    }
}

/// The value of a `gsettings get` line: `'Adwaita'` becomes `Adwaita`, `24` stays `24`.
fn gsettings_value(output: &str) -> &str {
    output.trim().trim_matches('\'')
}

#[cfg(target_os = "linux")]
fn desktop_cursor() -> DesktopCursor {
    let get = |key: &str| {
        let out = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", key]).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    DesktopCursor {
        theme: get("cursor-theme").map(|v| gsettings_value(&v).to_owned()),
        size: get("cursor-size").and_then(|v| gsettings_value(&v).parse().ok()),
    }
}

/// Sets `XCURSOR_PATH`, `XCURSOR_THEME` and `XCURSOR_SIZE` where a Wayland session leaves them
/// unset. Call first thing in `main`, while the process is single-threaded.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub fn apply() {
    let host: Vec<&str> = FLATPAK_HOST_ICONS.iter().copied().filter(|p| std::path::Path::new(p).is_dir()).collect();
    for (name, value) in plan(|n| std::env::var_os(n), &host, desktop_cursor()) {
        log::debug!("cursor theme: {name}={value:?}");
        // SAFETY: called at the top of `main`, before the app starts any thread.
        unsafe { std::env::set_var(name, value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| OsString::from(v))
    }

    fn adwaita() -> DesktopCursor {
        DesktopCursor { theme: Some("Adwaita".into()), size: Some(24) }
    }

    #[test]
    fn a_wayland_session_gets_the_desktop_theme_and_the_host_icons() {
        let got = plan(env(&[("WAYLAND_DISPLAY", "wayland-0")]), &["/run/host/share/icons"], adwaita());
        assert_eq!(
            got,
            vec![
                ("XCURSOR_PATH", OsString::from("/run/host/share/icons")),
                ("XCURSOR_THEME", OsString::from("Adwaita")),
                ("XCURSOR_SIZE", OsString::from("24")),
            ]
        );
    }

    #[test]
    fn settings_the_user_made_and_other_sessions_stay_untouched() {
        let set = [("WAYLAND_DISPLAY", "wayland-0"), ("XCURSOR_PATH", "/x"), ("XCURSOR_THEME", "Bibata"), ("XCURSOR_SIZE", "32")];
        assert!(plan(env(&set), &["/run/host/share/icons"], adwaita()).is_empty());
        assert!(plan(env(&[("DISPLAY", ":0")]), &["/run/host/share/icons"], adwaita()).is_empty());
        // A theme-less desktop and an absurd size set nothing.
        let odd = DesktopCursor { theme: Some(String::new()), size: Some(0) };
        assert!(plan(env(&[("WAYLAND_DISPLAY", "wayland-0")]), &[], odd).is_empty());
    }

    /// A file system holding `files`: a path is a folder when a file lies below it. Compared as
    /// paths, so the joins match on Windows too, where they use `\`.
    fn fs<'a>(files: &'a [&'a str]) -> (impl Fn(&Path) -> bool + 'a, impl Fn(&Path) -> bool + 'a) {
        let is_file = move |p: &Path| files.iter().any(|f| Path::new(f) == p);
        let is_dir = move |p: &Path| files.iter().any(|f| Path::new(f) != p && Path::new(f).starts_with(p));
        (is_file, is_dir)
    }

    #[test]
    fn a_theme_is_usable_directly_or_through_inherits_and_missing_otherwise() {
        let files = ["/i/Bibata/cursors/left_ptr", "/i/Breeze/index.theme", "/i/Later/index.theme", "/i/Loop/index.theme", "/i/Plain/cursors/text"];
        let (is_file, is_dir) = fs(&files);
        let read = |p: &Path| {
            if p == Path::new("/i/Breeze/index.theme") {
                Some("[Icon Theme]\nInherits=Bibata, Other\n".to_owned())
            } else if p == Path::new("/i/Later/index.theme") {
                Some("Inherits = Other;Bibata\n".to_owned())
            } else if p == Path::new("/i/Loop/index.theme") {
                Some("Inherits=Loop\n".to_owned())
            } else {
                None
            }
        };
        let with = |theme: &'static str| {
            move |n: &str| (n == "XCURSOR_PATH").then(|| OsString::from("/i")).or((n == "XCURSOR_THEME").then(|| OsString::from(theme)))
        };
        assert!(theme_usable(with("Bibata"), None, read, &is_file, &is_dir));
        assert!(theme_usable(with("Breeze"), None, read, &is_file, &is_dir));
        // The loader follows only the first parent `Inherits` names.
        assert!(!theme_usable(with("Later"), None, read, &is_file, &is_dir), "Bibata is not the first parent");
        // No such theme, a theme without an arrow, an inheritance loop: nothing to load.
        assert!(!theme_usable(with("Nope"), None, read, &is_file, &is_dir));
        assert!(!theme_usable(with("Plain"), None, read, &is_file, &is_dir));
        assert!(!theme_usable(with("Loop"), None, read, &is_file, &is_dir));
        // Unset: the loader's default folders and the `default` theme.
        assert!(!theme_usable(|_| None, Some(Path::new("/home/u")), read, &is_file, &is_dir));
    }

    #[test]
    fn a_theme_folder_without_a_parent_falls_back_to_default() {
        let files = ["/i/Plain/cursors/text", "/i/default/cursors/arrow"];
        let (is_file, is_dir) = fs(&files);
        let env = env(&[("XCURSOR_PATH", "/i"), ("XCURSOR_THEME", "Plain")]);
        assert!(theme_usable(&env, None, |_| None, &is_file, &is_dir));
        // A theme that is not installed does not reach `default`.
        let missing = |n: &str| (n == "XCURSOR_PATH").then(|| OsString::from("/i")).or((n == "XCURSOR_THEME").then(|| OsString::from("Nope")));
        assert!(!theme_usable(missing, None, |_| None, &is_file, &is_dir));
    }

    #[test]
    fn themes_in_xdg_data_dirs_are_found_as_on_nixos() {
        let files = ["/run/current-system/sw/share/icons/Bibata/cursors/left_ptr", "/home/u/.nix-profile/share/icons/Mine/cursors/default"];
        let (is_file, is_dir) = fs(&files);
        let home = Some(Path::new("/home/u"));
        let nixos = |theme: &'static str| {
            move |n: &str| match n {
                "XDG_DATA_DIRS" => Some(OsString::from("~/.nix-profile/share::/run/current-system/sw/share")),
                "XCURSOR_THEME" => Some(OsString::from(theme)),
                _ => None,
            }
        };
        assert!(theme_usable(nixos("Bibata"), home, |_| None, &is_file, &is_dir), "a system theme");
        assert!(theme_usable(nixos("Mine"), home, |_| None, &is_file, &is_dir), "a profile theme, with `~` expanded");
        assert!(!theme_usable(nixos("Nope"), home, |_| None, &is_file, &is_dir));
        // Without a home folder, a `~` entry is skipped.
        assert!(!theme_usable(nixos("Mine"), None, |_| None, &is_file, &is_dir));
        // `XCURSOR_PATH` replaces every other folder, as in the loader.
        let only = |n: &str| match n {
            "XCURSOR_PATH" => Some(OsString::from("/elsewhere")),
            other => nixos("Bibata")(other),
        };
        assert!(!theme_usable(only, home, |_| None, &is_file, &is_dir));
    }

    #[test]
    fn xdg_data_home_and_the_other_default_folders_are_searched() {
        let files = ["/data/Bibata/cursors/left_ptr", "/home/u/.cursors/Old/cursors/default", "/usr/local/share/icons/Local/cursors/default"];
        let (is_file, is_dir) = fs(&files);
        let home = Some(Path::new("/home/u"));
        let with = |pairs: &'static [(&'static str, &'static str)]| move |n: &str| env(pairs)(n);
        assert!(theme_usable(with(&[("XDG_DATA_HOME", "/data"), ("XCURSOR_THEME", "Bibata")]), home, |_| None, &is_file, &is_dir));
        assert!(theme_usable(with(&[("XCURSOR_THEME", "Old")]), home, |_| None, &is_file, &is_dir));
        assert!(theme_usable(with(&[("XCURSOR_THEME", "Local")]), home, |_| None, &is_file, &is_dir));
        // `XDG_DATA_DIRS` replaces `/usr/local/share/icons` and `/usr/share/icons`.
        assert!(!theme_usable(with(&[("XDG_DATA_DIRS", "/nix"), ("XCURSOR_THEME", "Local")]), home, |_| None, &is_file, &is_dir));
    }

    #[test]
    fn without_a_cursor_theme_on_wayland_the_system_pointer_stays_alone() {
        let native = Caps::native(craft::host::target::Os::Linux);
        assert!(native.contains(Caps::SYSTEM_CURSOR));
        let without = shell_caps(native, true, || true, || false);
        assert!(!without.contains(Caps::SYSTEM_CURSOR), "Wayland with no cursor theme: no painted cursor beside the system pointer");
        assert_eq!(without.union(Caps::SYSTEM_CURSOR), native, "only the system cursor is left out");
        let shape_unasked = || panic!("the compositor is asked only when no theme is found");
        assert_eq!(shell_caps(native, true, || false, shape_unasked), native, "Wayland with a theme");
        assert_eq!(shell_caps(native, false, || panic!("the theme is looked up only on Wayland"), shape_unasked), native, "X11 and XWayland");
    }

    #[test]
    fn a_compositor_that_draws_cursor_shapes_keeps_the_tool_cursors_without_a_theme() {
        let native = Caps::native(craft::host::target::Os::Linux);
        assert_eq!(shell_caps(native, true, || true, || true), native, "Wayland with cursor-shape and no theme");
    }

    #[test]
    fn an_inherited_wayland_socket_is_not_taken_by_the_cursor_shape_probe() {
        assert!(!may_probe(env(&[("WAYLAND_SOCKET", "5"), ("WAYLAND_DISPLAY", "wayland-0")])));
        assert!(may_probe(env(&[("WAYLAND_DISPLAY", "wayland-0")])));
        assert!(may_probe(env(&[("WAYLAND_SOCKET", ""), ("WAYLAND_DISPLAY", "wayland-0")])));
    }

    #[test]
    fn gsettings_output_is_unquoted() {
        assert_eq!(gsettings_value("'Adwaita'\n"), "Adwaita");
        assert_eq!(gsettings_value("24\n"), "24");
    }
}
