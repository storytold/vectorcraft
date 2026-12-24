//! Linux global menu bar backend (`com.canonical.dbusmenu`), attached via Wayland
//! `org_kde_kwin_appmenu_manager` (Cutefish, KDE Plasma Wayland) with X11 / XWayland
//! `com.canonical.AppMenu.Registrar` fallback.
//!
//! When a compositor or desktop registrar hosts the menu, `install` returns a `NativeMenu` which
//! causes VectorCraft to hide its in-window menu bar and keep the menus synced in the OS global
//! menu bar. Passing `--in-window-menus` or setting `VECTORCRAFT_IN_WINDOW_MENUS=1` or
//! `VECTORCRAFT_NO_GLOBAL_MENU=1` keeps the menus inside the window.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use craft::keymap::{Chord, CommandRef, Key, Mods};
use craft::menu::{Alternate, Backend, Dispatch, Event as MenuEvent, Item, ItemKind, MenuBar, NativeMenu, Node};
use wayland_backend::sys::client::{Backend as WlBackend, ObjectId as WlObjectId};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection as WlConnection, Dispatch as WlDispatch, Proxy as _, QueueHandle};
use winit::raw_window_handle::{HasDisplayHandle as _, HasWindowHandle as _, RawDisplayHandle, RawWindowHandle};
use zbus::blocking::Connection as DbusConnection;
use zbus::blocking::proxy::Proxy as DbusProxy;
use zbus::interface;
use zbus::zvariant::{Array, Dict, ObjectPath, OwnedValue, Signature, StructureBuilder, Value};

const MENU_OBJECT_PATH: &str = "/MenuBar";

#[allow(
    clippy::all,
    clippy::pedantic,
    unsafe_code,
    dead_code,
    unused_imports,
    missing_docs
)]
mod kwin_appmenu {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("./src/org_kde_kwin_appmenu.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("./src/org_kde_kwin_appmenu.xml");
}

use kwin_appmenu::org_kde_kwin_appmenu::OrgKdeKwinAppmenu;
use kwin_appmenu::org_kde_kwin_appmenu_manager::OrgKdeKwinAppmenuManager;

/// Install the Linux global menu backend if a desktop global menu host (Wayland
/// `org_kde_kwin_appmenu_manager` or X11 `com.canonical.AppMenu.Registrar`) is available.
pub(crate) fn install(
    ctx: &egui::Context,
    window: Option<&Arc<winit::window::Window>>,
    initial_bar: &MenuBar,
) -> Option<NativeMenu> {
    if std::env::var_os("VECTORCRAFT_NO_GLOBAL_MENU").is_some_and(|v| !v.is_empty() && v != "0") {
        log::info!("linux global menu disabled by VECTORCRAFT_NO_GLOBAL_MENU");
        return None;
    }
    let window = window?;

    let shared = Arc::new(Mutex::new(SharedState::new(ctx.clone(), initial_bar)));

    let conn = match DbusConnection::session() {
        Ok(c) => c,
        Err(e) => {
            log::debug!("linux global menu: cannot connect to session D-Bus: {e}");
            return None;
        }
    };

    let service = DBusMenuService { shared: shared.clone() };
    if let Err(e) = conn.object_server().at(MENU_OBJECT_PATH, service) {
        log::warn!("linux global menu: failed to register {MENU_OBJECT_PATH} on D-Bus: {e}");
        return None;
    }

    let unique_name = match conn.unique_name() {
        Some(name) => name.as_str().to_owned(),
        None => {
            log::warn!("linux global menu: session D-Bus connection has no unique name");
            return None;
        }
    };

    let host = attach_host(window, &conn, &unique_name)?;

    log::info!(
        "linux global menu active on {} at {} ({})",
        unique_name,
        MENU_OBJECT_PATH,
        host.kind()
    );

    Some(NativeMenu::new(Box::new(LinuxMenuBackend {
        conn,
        shared,
        _host: host,
    })))
}

struct LinuxMenuBackend {
    conn: DbusConnection,
    shared: Arc<Mutex<SharedState>>,
    _host: HostAttachment,
}

impl Backend for LinuxMenuBackend {
    fn sync(&mut self, bar: &MenuBar) {
        let new_snapshot = MenuSnapshot::from_bar(bar);
        let revision = {
            let mut guard = lock(&self.shared);
            if guard.snapshot == new_snapshot {
                return;
            }
            guard.revision = guard.revision.wrapping_add(1).max(1);
            guard.snapshot = new_snapshot;
            guard.revision
        };
        if let Err(e) = self.conn.emit_signal(
            None::<&str>,
            MENU_OBJECT_PATH,
            "com.canonical.dbusmenu",
            "LayoutUpdated",
            &(revision, 0i32),
        ) {
            log::debug!("linux global menu: LayoutUpdated signal failed: {e}");
        }
    }

    fn drain(&mut self) -> Vec<MenuEvent> {
        let mut guard = lock(&self.shared);
        std::mem::take(&mut guard.pending)
    }

    fn key_equivalent(&self, _item: &Item) -> bool {
        false
    }

    fn attach(&mut self, dispatch: Dispatch) {
        let mut guard = lock(&self.shared);
        guard.dispatch = Some(dispatch);
    }
}

enum HostAttachment {
    Wayland(WaylandHost),
    X11(X11Host),
}

impl HostAttachment {
    fn kind(&self) -> &'static str {
        match self {
            HostAttachment::Wayland(_) => "Wayland org_kde_kwin_appmenu",
            HostAttachment::X11(_) => "X11 com.canonical.AppMenu.Registrar",
        }
    }
}

struct WaylandHost {
    appmenu: OrgKdeKwinAppmenu,
    manager: OrgKdeKwinAppmenuManager,
    manager_version: u32,
    conn: WlConnection,
    // Keep the winit Window alive so the foreign wl_display outlives our Wayland proxies.
    _window: Arc<winit::window::Window>,
}

impl Drop for WaylandHost {
    fn drop(&mut self) {
        self.appmenu.release();
        if self.manager_version >= 2 {
            self.manager.release();
        }
        let _ = self.conn.flush();
    }
}

struct X11Host {
    conn: DbusConnection,
    xid: u32,
}

impl Drop for X11Host {
    fn drop(&mut self) {
        if let Ok(proxy) = DbusProxy::new(
            &self.conn,
            "com.canonical.AppMenu.Registrar",
            "/com/canonical/AppMenu/Registrar",
            "com.canonical.AppMenu.Registrar",
        ) {
            let _: zbus::Result<()> = proxy.call("UnregisterWindow", &(self.xid,));
        }
    }
}

fn attach_host(
    window: &Arc<winit::window::Window>,
    dbus_conn: &DbusConnection,
    unique_name: &str,
) -> Option<HostAttachment> {
    let window_handle = window.window_handle().ok()?.as_raw();
    let display_handle = window.display_handle().ok()?.as_raw();

    match (window_handle, display_handle) {
        (RawWindowHandle::Wayland(wh), RawDisplayHandle::Wayland(dh)) => {
            attach_wayland(window, wh.surface.as_ptr(), dh.display.as_ptr(), unique_name)
                .map(HostAttachment::Wayland)
        }
        (RawWindowHandle::Xlib(xh), _) => {
            let xid = u32::try_from(xh.window).ok()?;
            attach_x11(dbus_conn, xid).map(HostAttachment::X11)
        }
        (RawWindowHandle::Xcb(xh), _) => {
            attach_x11(dbus_conn, xh.window.get()).map(HostAttachment::X11)
        }
        _ => None,
    }
}

struct WaylandBindState {
    manager_global: Option<(u32, u32)>,
}

impl WlDispatch<WlRegistry, ()> for WaylandBindState {
    fn event(
        state: &mut Self,
        _proxy: &WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global { name, interface, version } = event
            && interface == "org_kde_kwin_appmenu_manager"
        {
            state.manager_global = Some((name, version.min(2)));
        }
    }
}

impl WlDispatch<OrgKdeKwinAppmenuManager, ()> for WaylandBindState {
    fn event(
        _state: &mut Self,
        _proxy: &OrgKdeKwinAppmenuManager,
        _event: <OrgKdeKwinAppmenuManager as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl WlDispatch<OrgKdeKwinAppmenu, ()> for WaylandBindState {
    fn event(
        _state: &mut Self,
        _proxy: &OrgKdeKwinAppmenu,
        _event: <OrgKdeKwinAppmenu as wayland_client::Proxy>::Event,
        _data: &(),
        _conn: &WlConnection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

#[allow(unsafe_code)]
fn attach_wayland(
    window: &Arc<winit::window::Window>,
    surface_ptr: *mut std::ffi::c_void,
    display_ptr: *mut std::ffi::c_void,
    unique_name: &str,
) -> Option<WaylandHost> {
    // SAFETY: `display_ptr` is the live `wl_display` owned by `window`, and `WaylandHost` retains
    // an `Arc<Window>` that outlives all proxies created from this foreign backend.
    let backend = unsafe { WlBackend::from_foreign_display(display_ptr.cast()) };
    let conn = WlConnection::from_backend(backend);

    // SAFETY: `surface_ptr` is the live `wl_surface` proxy belonging to `window` on `display_ptr`.
    let surface_id = unsafe { WlObjectId::from_ptr(WlSurface::interface(), surface_ptr.cast()) }.ok()?;
    let surface = WlSurface::from_id(&conn, surface_id).ok()?;

    let mut queue = conn.new_event_queue::<WaylandBindState>();
    let qh = queue.handle();
    let registry = conn.display().get_registry(&qh, ());
    let mut state = WaylandBindState { manager_global: None };

    if let Err(e) = queue.roundtrip(&mut state) {
        log::debug!("linux global menu: Wayland registry roundtrip failed: {e}");
        return None;
    }

    let Some((global_name, version)) = state.manager_global else {
        log::info!("linux global menu: compositor does not advertise org_kde_kwin_appmenu_manager");
        return None;
    };

    let manager: OrgKdeKwinAppmenuManager = registry.bind(global_name, version, &qh, ());
    let appmenu = manager.create(&surface, &qh, ());
    appmenu.set_address(unique_name.to_owned(), MENU_OBJECT_PATH.to_owned());
    if let Err(e) = conn.flush() {
        log::warn!("linux global menu: Wayland flush failed: {e}");
        return None;
    }
    let _ = queue.roundtrip(&mut state);

    Some(WaylandHost {
        appmenu,
        manager,
        manager_version: version,
        conn,
        _window: window.clone(),
    })
}

fn attach_x11(conn: &DbusConnection, xid: u32) -> Option<X11Host> {
    let proxy = DbusProxy::new(
        conn,
        "com.canonical.AppMenu.Registrar",
        "/com/canonical/AppMenu/Registrar",
        "com.canonical.AppMenu.Registrar",
    )
    .ok()?;
    let path = ObjectPath::try_from(MENU_OBJECT_PATH).ok()?;
    match proxy.call::<_, _, ()>("RegisterWindow", &(xid, path)) {
        Ok(()) => Some(X11Host { conn: conn.clone(), xid }),
        Err(e) => {
            log::info!("linux global menu: com.canonical.AppMenu.Registrar unavailable: {e}");
            None
        }
    }
}

struct SharedState {
    ctx: egui::Context,
    revision: u32,
    snapshot: MenuSnapshot,
    dispatch: Option<Dispatch>,
    pending: Vec<MenuEvent>,
}

impl SharedState {
    fn new(ctx: egui::Context, bar: &MenuBar) -> Self {
        Self {
            ctx,
            revision: 1,
            snapshot: MenuSnapshot::from_bar(bar),
            dispatch: None,
            pending: Vec::new(),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, PartialEq)]
struct MenuSnapshot {
    nodes: HashMap<i32, SnapshotNode>,
    actions: HashMap<i32, MenuAction>,
}

#[derive(Clone, Debug, PartialEq)]
struct SnapshotNode {
    id: i32,
    kind: NodeKind,
    label: String,
    enabled: bool,
    toggle: Option<(ToggleKind, bool)>,
    shortcut: Option<Vec<String>>,
    children: Vec<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeKind {
    Root,
    Submenu,
    Item,
    Separator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToggleKind {
    Check,
    Radio,
}

#[derive(Clone, Debug, PartialEq)]
struct MenuAction {
    command: CommandRef,
    shortcut: Option<Chord>,
    layout_shortcut: bool,
    alternate: Option<Alternate>,
}

impl MenuSnapshot {
    fn from_bar(bar: &MenuBar) -> Self {
        let mut builder = SnapshotBuilder {
            next_id: 1,
            nodes: HashMap::new(),
            actions: HashMap::new(),
        };
        let mut top_ids = Vec::with_capacity(bar.menus.len());
        for menu in &bar.menus {
            let child_ids = builder.add_nodes(&menu.children);
            if child_ids.is_empty() {
                continue;
            }
            let id = builder.alloc_id();
            builder.nodes.insert(
                id,
                SnapshotNode {
                    id,
                    kind: NodeKind::Submenu,
                    label: escape_dbusmenu_label(&menu.title),
                    enabled: true,
                    toggle: None,
                    shortcut: None,
                    children: child_ids,
                },
            );
            top_ids.push(id);
        }
        builder.nodes.insert(
            0,
            SnapshotNode {
                id: 0,
                kind: NodeKind::Root,
                label: String::new(),
                enabled: true,
                toggle: None,
                shortcut: None,
                children: top_ids,
            },
        );
        Self {
            nodes: builder.nodes,
            actions: builder.actions,
        }
    }

    fn props_of(&self, id: i32, filter: &[String]) -> HashMap<String, OwnedValue> {
        let Some(node) = self.nodes.get(&id) else {
            return HashMap::new();
        };
        let want = |name: &str| filter.is_empty() || filter.iter().any(|p| p == name);
        let mut map: HashMap<String, OwnedValue> = HashMap::new();

        let insert_str = |m: &mut HashMap<String, OwnedValue>, k: &str, v: &str| {
            if let Ok(ov) = OwnedValue::try_from(Value::from(v)) {
                m.insert(k.to_owned(), ov);
            }
        };
        let insert_bool = |m: &mut HashMap<String, OwnedValue>, k: &str, v: bool| {
            if let Ok(ov) = OwnedValue::try_from(Value::from(v)) {
                m.insert(k.to_owned(), ov);
            }
        };
        let insert_i32 = |m: &mut HashMap<String, OwnedValue>, k: &str, v: i32| {
            if let Ok(ov) = OwnedValue::try_from(Value::from(v)) {
                m.insert(k.to_owned(), ov);
            }
        };

        match node.kind {
            NodeKind::Root => {
                if want("children-display") {
                    insert_str(&mut map, "children-display", "submenu");
                }
            }
            NodeKind::Separator => {
                if want("type") {
                    insert_str(&mut map, "type", "separator");
                }
                if want("visible") {
                    insert_bool(&mut map, "visible", true);
                }
            }
            NodeKind::Submenu => {
                if want("label") {
                    insert_str(&mut map, "label", &node.label);
                }
                if want("enabled") {
                    insert_bool(&mut map, "enabled", node.enabled);
                }
                if want("visible") {
                    insert_bool(&mut map, "visible", true);
                }
                if want("children-display") {
                    insert_str(&mut map, "children-display", "submenu");
                }
            }
            NodeKind::Item => {
                if want("label") {
                    insert_str(&mut map, "label", &node.label);
                }
                if want("enabled") {
                    insert_bool(&mut map, "enabled", node.enabled);
                }
                if want("visible") {
                    insert_bool(&mut map, "visible", true);
                }
                if let Some((toggle_kind, checked)) = node.toggle {
                    if want("toggle-type") {
                        let kind_str = match toggle_kind {
                            ToggleKind::Check => "checkmark",
                            ToggleKind::Radio => "radio",
                        };
                        insert_str(&mut map, "toggle-type", kind_str);
                    }
                    if want("toggle-state") {
                        insert_i32(&mut map, "toggle-state", if checked { 1 } else { 0 });
                    }
                }
                if let Some(ref sc) = node.shortcut
                    && want("shortcut")
                {
                    let aas: Vec<Vec<String>> = vec![sc.clone()];
                    if let Ok(ov) = OwnedValue::try_from(Value::from(aas)) {
                        map.insert("shortcut".to_owned(), ov);
                    }
                }
            }
        }
        map
    }

    fn build_layout_tuple(&self, id: i32, depth: i32, filter: &[String]) -> DBusMenuLayout {
        let props = self.props_of(id, filter);
        let children = if depth == 0 {
            Vec::new()
        } else {
            let next_depth = if depth < 0 { -1 } else { depth - 1 };
            self.nodes
                .get(&id)
                .map(|n| {
                    n.children
                        .iter()
                        .filter_map(|&cid| self.build_layout_variant(cid, next_depth, filter))
                        .collect()
                })
                .unwrap_or_default()
        };
        (id, props, children)
    }

    fn build_layout_variant(&self, id: i32, depth: i32, filter: &[String]) -> Option<OwnedValue> {
        let (node_id, props, children) = self.build_layout_tuple(id, depth, filter);
        let mut dict = Dict::new(&Signature::Str, &Signature::Variant);
        for (k, v) in props {
            let inner: Value<'_> = v.into();
            if let Err(e) = dict.append(Value::from(k), Value::Value(Box::new(inner))) {
                log::warn!("linux global menu: dict append failed on node {node_id}: {e}");
            }
        }
        let mut arr = Array::new(&Signature::Variant);
        for child in children {
            let inner: Value<'_> = child.into();
            if let Err(e) = arr.append(Value::Value(Box::new(inner))) {
                log::warn!("linux global menu: array append failed on node {node_id}: {e}");
            }
        }
        let structure = StructureBuilder::new()
            .append_field(Value::I32(node_id))
            .append_field(Value::Dict(dict))
            .append_field(Value::Array(arr))
            .build()
            .ok()?;
        OwnedValue::try_from(Value::Structure(structure)).ok()
    }
}

struct SnapshotBuilder {
    next_id: i32,
    nodes: HashMap<i32, SnapshotNode>,
    actions: HashMap<i32, MenuAction>,
}

impl SnapshotBuilder {
    fn alloc_id(&mut self) -> i32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn add_nodes(&mut self, nodes: &[Node]) -> Vec<i32> {
        let mut ids = Vec::with_capacity(nodes.len());
        for node in nodes {
            match node {
                Node::Separator => {
                    let id = self.alloc_id();
                    self.nodes.insert(
                        id,
                        SnapshotNode {
                            id,
                            kind: NodeKind::Separator,
                            label: String::new(),
                            enabled: true,
                            toggle: None,
                            shortcut: None,
                            children: Vec::new(),
                        },
                    );
                    ids.push(id);
                }
                Node::Heading(text) => {
                    let id = self.alloc_id();
                    self.nodes.insert(
                        id,
                        SnapshotNode {
                            id,
                            kind: NodeKind::Item,
                            label: escape_dbusmenu_label(text),
                            enabled: false,
                            toggle: None,
                            shortcut: None,
                            children: Vec::new(),
                        },
                    );
                    ids.push(id);
                }
                Node::Item(item) => {
                    let id = self.alloc_id();
                    let toggle = match item.kind {
                        ItemKind::Check(on) => Some((ToggleKind::Check, on)),
                        ItemKind::Radio(on) => Some((ToggleKind::Radio, on)),
                        _ => None,
                    };
                    let shortcut = item.shortcut.as_ref().and_then(chord_to_dbusmenu);
                    self.nodes.insert(
                        id,
                        SnapshotNode {
                            id,
                            kind: NodeKind::Item,
                            label: escape_dbusmenu_label(&item.label),
                            enabled: item.enabled,
                            toggle,
                            shortcut,
                            children: Vec::new(),
                        },
                    );
                    self.actions.insert(
                        id,
                        MenuAction {
                            command: item.command.clone(),
                            shortcut: item.shortcut,
                            layout_shortcut: item.layout_shortcut,
                            alternate: item.alternate.clone(),
                        },
                    );
                    ids.push(id);
                }
                Node::Submenu {
                    label,
                    children,
                    enabled,
                    ..
                } => {
                    let child_ids = self.add_nodes(children);
                    let id = self.alloc_id();
                    self.nodes.insert(
                        id,
                        SnapshotNode {
                            id,
                            kind: NodeKind::Submenu,
                            label: escape_dbusmenu_label(label),
                            enabled: *enabled && !child_ids.is_empty(),
                            toggle: None,
                            shortcut: None,
                            children: child_ids,
                        },
                    );
                    ids.push(id);
                }
                Node::Standard { .. } => {}
                _ => {}
            }
        }
        ids
    }
}

fn escape_dbusmenu_label(label: &str) -> String {
    label.replace('_', "__")
}

fn chord_to_dbusmenu(chord: &Chord) -> Option<Vec<String>> {
    let mut parts = Vec::with_capacity(4);
    if chord.mods.cmd || chord.mods.ctrl {
        parts.push("Control".to_owned());
    }
    if chord.mods.alt {
        parts.push("Alt".to_owned());
    }
    if chord.mods.shift {
        parts.push("Shift".to_owned());
    }
    let key_str = match chord.key {
        Key::Escape => "Escape",
        Key::Tab => "Tab",
        Key::Backspace => "BackSpace",
        Key::Enter => "Return",
        Key::Space => "space",
        Key::Insert => "Insert",
        Key::Delete => "Delete",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "Page_Up",
        Key::PageDown => "Page_Down",
        Key::Up => "Up",
        Key::Down => "Down",
        Key::Left => "Left",
        Key::Right => "Right",
        Key::Minus => "minus",
        Key::Equals => "equal",
        Key::Plus => "plus",
        Key::OpenBracket => "bracketleft",
        Key::CloseBracket => "bracketright",
        Key::OpenCurlyBracket => "braceleft",
        Key::CloseCurlyBracket => "braceright",
        Key::Backslash => "backslash",
        Key::Pipe => "bar",
        Key::Semicolon => "semicolon",
        Key::Colon => "colon",
        Key::Quote => "apostrophe",
        Key::Backtick => "grave",
        Key::Comma => "comma",
        Key::Period => "period",
        Key::Slash => "slash",
        Key::Questionmark => "question",
        Key::Exclamationmark => "exclam",
        other => other.name(),
    };
    parts.push(key_str.to_owned());
    Some(parts)
}

type DBusMenuLayout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

struct DBusMenuService {
    shared: Arc<Mutex<SharedState>>,
}

#[interface(name = "com.canonical.dbusmenu")]
impl DBusMenuService {
    #[zbus(property, name = "Version")]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property, name = "TextDirection")]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property, name = "Status")]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property, name = "IconThemePath")]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(name = "GetLayout")]
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, DBusMenuLayout)> {
        let guard = lock(&self.shared);
        let layout = guard
            .snapshot
            .build_layout_tuple(parent_id, recursion_depth, &property_names);
        Ok((guard.revision, layout))
    }

    #[zbus(name = "GetGroupProperties")]
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<Vec<(i32, HashMap<String, OwnedValue>)>> {
        let guard = lock(&self.shared);
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if guard.snapshot.nodes.contains_key(&id) {
                out.push((id, guard.snapshot.props_of(id, &property_names)));
            }
        }
        Ok(out)
    }

    #[zbus(name = "GetProperty")]
    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let guard = lock(&self.shared);
        let filter = vec![name.clone()];
        let mut props = guard.snapshot.props_of(id, &filter);
        props
            .remove(&name)
            .ok_or_else(|| zbus::fdo::Error::Failed(format!("property {name} not found on item {id}")))
    }

    #[zbus(name = "Event")]
    fn event(
        &self,
        id: i32,
        event_id: String,
        _data: OwnedValue,
        _timestamp: u32,
    ) -> zbus::fdo::Result<()> {
        self.handle_event(id, &event_id);
        Ok(())
    }

    #[zbus(name = "EventGroup")]
    fn event_group(
        &self,
        events: Vec<(i32, String, OwnedValue, u32)>,
    ) -> zbus::fdo::Result<Vec<i32>> {
        let mut not_found = Vec::new();
        for (id, event_id, _, _) in events {
            if !self.handle_event(id, &event_id) {
                not_found.push(id);
            }
        }
        Ok(not_found)
    }

    #[zbus(name = "AboutToShow")]
    fn about_to_show(&self, _id: i32) -> zbus::fdo::Result<bool> {
        let mut guard = lock(&self.shared);
        guard.pending.push(MenuEvent::Opened);
        guard.ctx.request_repaint();
        Ok(false)
    }

    #[zbus(name = "AboutToShowGroup")]
    fn about_to_show_group(&self, _ids: Vec<i32>) -> zbus::fdo::Result<(Vec<i32>, Vec<i32>)> {
        let mut guard = lock(&self.shared);
        guard.pending.push(MenuEvent::Opened);
        guard.ctx.request_repaint();
        Ok((Vec::new(), Vec::new()))
    }
}

impl DBusMenuService {
    fn handle_event(&self, id: i32, event_id: &str) -> bool {
        let mut guard = lock(&self.shared);
        if !guard.snapshot.nodes.contains_key(&id) {
            return false;
        }
        match event_id {
            "clicked" => {
                if let Some(action) = guard.snapshot.actions.get(&id).cloned() {
                    let ev = match &guard.dispatch {
                        Some(dispatch) => dispatch.chosen(
                            &action.command,
                            action.shortcut.as_ref(),
                            action.layout_shortcut,
                            false,
                            Mods::NONE,
                            action.alternate.as_ref(),
                        ),
                        None => MenuEvent::Click(action.command),
                    };
                    guard.pending.push(ev);
                    guard.ctx.request_repaint();
                }
            }
            "opened" => {
                guard.pending.push(MenuEvent::Opened);
                guard.ctx.request_repaint();
            }
            _ => {}
        }
        true
    }
}
