//! How long a font fetch may take before it is aborted. The browser gives out a file it checks
//! against an integrity value only once all of it has arrived, so a fetch that has stalled looks the
//! same as a slow one: the limit follows the file's size.

/// The least a fetch gets, whatever the file's size.
pub const MIN_TIMEOUT_MS: i32 = 120_000;
/// The slowest connection, in bytes per second, that still completes a large file.
const SLOWEST_BYTES_PER_SECOND: u64 = 32 * 1024;

/// The timeout for a file of `size` bytes, in milliseconds: the time the file takes at
/// [`SLOWEST_BYTES_PER_SECOND`], and at least [`MIN_TIMEOUT_MS`].
pub fn for_size(size: u64) -> i32 {
    let ms = size.saturating_mul(1000) / SLOWEST_BYTES_PER_SECOND;
    i32::try_from(ms).unwrap_or(i32::MAX).max(MIN_TIMEOUT_MS)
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
}
