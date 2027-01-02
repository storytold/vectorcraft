//! Monotonic time for plug-in deadlines and deferred drawing.

#[cfg(not(all(target_family = "wasm", target_os = "unknown", feature = "web-clock")))]
pub(crate) use std::time::Instant;
#[cfg(all(target_family = "wasm", target_os = "unknown", feature = "web-clock"))]
pub(crate) use web_time::Instant;

/// The system or page clock. On standalone Wasm, reading the system clock would panic.
pub(crate) fn now() -> Option<Instant> {
    #[cfg(all(target_family = "wasm", target_os = "unknown", not(feature = "web-clock")))]
    {
        None
    }
    #[cfg(not(all(target_family = "wasm", target_os = "unknown", not(feature = "web-clock"))))]
    {
        Some(Instant::now())
    }
}
