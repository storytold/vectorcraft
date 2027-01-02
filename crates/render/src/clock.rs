#[cfg(test)]
thread_local! {
    /// What [`now`] gives next on this thread, when a test sets it ([`set_steps_from`]).
    static STEPS: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Have [`now`] give `time` on this thread, and one microsecond more each time it is asked. `None` has it
/// tell the time again.
#[cfg(test)]
pub(crate) fn set_steps_from(time: Option<u64>) {
    STEPS.set(time);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn now() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    #[cfg(test)]
    if let Some(time) = STEPS.get() {
        STEPS.set(Some(time.saturating_add(1)));
        return time;
    }
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn now() -> u64 {
    0
}
