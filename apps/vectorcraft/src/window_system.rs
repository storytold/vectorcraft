//! The native shell's monitor topology and platform window services.

use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use craft::behavior::{Monitor, MonitorKey};
use craft::window::system::{HeldButtons, SystemWindows, WindowSystem};
use winit::window::Window;

/// The displays in physical desktop coordinates and the one containing the main window.
pub(super) fn monitor_layout(window: &Window) -> (Vec<Monitor>, Option<usize>) {
    let handles: Vec<_> = window.available_monitors().collect();
    let home = window.current_monitor().or_else(|| window.primary_monitor()).and_then(|monitor| handles.iter().position(|m| *m == monitor));
    let monitors = handles
        .iter()
        .map(|handle| {
            let size = handle.size();
            let size = [size.width, size.height];
            let pos = handle.position();
            let monitor = Monitor::new(MonitorKey::new(handle.name().unwrap_or_default(), size), [pos.x, pos.y], size, handle.scale_factor() as f32);
            #[cfg(windows)]
            let monitor = windows_work_area(monitor, pos.x, pos.y);
            monitor
        })
        .collect();
    (monitors, home)
}

#[cfg(windows)]
fn windows_work_area(monitor: Monitor, x: i32, y: i32) -> Monitor {
    use winsafe::{HMONITOR, POINT, co};
    let Ok(info) = HMONITOR::MonitorFromPoint(POINT { x, y }, co::MONITOR::DEFAULTTONULL).GetMonitorInfo() else { return monitor };
    let work = info.rcWork;
    let (Ok(width), Ok(height)) = (u32::try_from(work.right - work.left), u32::try_from(work.bottom - work.top)) else { return monitor };
    monitor.with_work_px([work.left, work.top], [width, height])
}

pub(super) struct DesktopWindows {
    window: Weak<Window>,
    monitors: Mutex<Option<(Instant, Vec<Monitor>)>>,
}

impl DesktopWindows {
    pub(super) fn new(window: Option<&Arc<Window>>) -> Self {
        Self { window: window.map(Arc::downgrade).unwrap_or_default(), monitors: Mutex::default() }
    }
}

impl WindowSystem for DesktopWindows {
    fn desktop_pointer(&self) -> Option<[f32; 2]> {
        SystemWindows.desktop_pointer()
    }
    fn buttons_held(&self) -> Option<HeldButtons> {
        SystemWindows.buttons_held()
    }
    fn discard_marked_text(&self) -> bool {
        SystemWindows.discard_marked_text()
    }
    fn command_held(&self) -> Option<bool> {
        SystemWindows.command_held()
    }
    fn warp_pointer(&self, to: [f32; 2]) -> bool {
        SystemWindows.warp_pointer(to)
    }

    fn monitors(&self) -> Vec<Monitor> {
        // Popup layout can ask several times per frame. Refresh after display changes settle.
        let mut cached = self.monitors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((when, displays)) = cached.as_ref()
            && when.elapsed() < Duration::from_secs(1)
        {
            return displays.clone();
        }
        let Some(window) = self.window.upgrade() else { return Vec::new() };
        let (displays, _) = monitor_layout(&window);
        *cached = Some((Instant::now(), displays.clone()));
        displays
    }
}
