//! How long a font fetch waits: for the next bytes, and for the whole file.

/// How long a fetch waits for an answer to start, and then for each next part of it.
pub const STALL_MS: i32 = 30_000;
/// The least a fetch gets for the whole file, whatever the file's size.
pub const MIN_TIMEOUT_MS: i32 = 120_000;
/// The slowest connection, in bytes per second, that still completes a large file in one fetch.
const SLOWEST_BYTES_PER_SECOND: u64 = 32 * 1024;

/// The most time a file of `size` bytes gets, in milliseconds: the time it takes at
/// [`SLOWEST_BYTES_PER_SECOND`], and at least [`MIN_TIMEOUT_MS`].
pub fn for_size(size: u64) -> i32 {
    let ms = size.saturating_mul(1000) / SLOWEST_BYTES_PER_SECOND;
    i32::try_from(ms).unwrap_or(i32::MAX).max(MIN_TIMEOUT_MS)
}

/// What a fetch waits for at most.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For the next bytes.
    pub stall_ms: i32,
    /// For the whole file.
    pub total_ms: i32,
}

impl Limits {
    /// [`STALL_MS`] for the next bytes and `total_ms` for the whole file.
    pub const fn within(total_ms: i32) -> Self {
        Self { stall_ms: STALL_MS, total_ms }
    }

    /// How long a fetch that began at `started` waits for the next bytes at `now`, both in
    /// milliseconds. `None` once its time is up.
    pub fn wait_ms(self, started: f64, now: f64) -> Option<i32> {
        let left = (f64::from(self.total_ms) - (now - started)).ceil();
        (left >= 1.0).then(|| left.min(f64::from(self.stall_ms)) as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_file_gets_longer_than_a_small_one() {
        assert_eq!(for_size(0), MIN_TIMEOUT_MS);
        assert_eq!(for_size(280_000), MIN_TIMEOUT_MS);
        // The size of the Chinese interface face, over a connection of 40 KiB a second.
        let size = 16_437_364;
        assert!(u64::try_from(for_size(size)).unwrap() > size * 1000 / (40 * 1024));
        assert_eq!(for_size(u64::MAX), i32::MAX);
    }

    #[test]
    fn a_wait_ends_with_the_time_for_the_whole_file() {
        let limits = Limits { stall_ms: 30, total_ms: 100 };
        let waits = [5.0, 74.0, 75.5, 104.5, 105.0, 200.0].map(|now| limits.wait_ms(5.0, now));
        assert_eq!(waits, [Some(30), Some(30), Some(30), Some(1), None, None]);
        assert_eq!(limits.wait_ms(5.0, 85.0), Some(20));
    }
}
