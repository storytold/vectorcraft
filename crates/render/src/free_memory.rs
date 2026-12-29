//! The memory a program can still take without swapping, which decides how much of a file is read
//! ([`vectorcraft_doc::source::need_memory`]).

/// The memory a program can still take in bytes (`MemAvailable` in `/proc/meminfo`), or what the memory
/// limits of the process's cgroups leave where that is less.
#[cfg(target_os = "linux")]
pub fn free_memory() -> Option<u64> {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    let kib = field(&read("/proc/meminfo")?, "MemAvailable:")?;
    let free = kib.checked_mul(1024)?;
    let cgroups = read("/proc/self/cgroup").unwrap_or_default();
    let mounts = read("/proc/self/mountinfo").unwrap_or_default();
    capped_free_memory(free, &cgroups, &mounts, read)
}

/// Caps host free memory at the cgroup allowances, or returns unknown if any allowance is unknown.
#[cfg(any(target_os = "linux", test))]
fn capped_free_memory(free: u64, cgroups: &str, mounts: &str, read: impl Fn(&str) -> Option<String>) -> Option<u64> {
    let unknown = std::cell::Cell::new(false);
    let left = crate::images::cgroup_limit(cgroups, mounts, |path| match left_in_cgroup(path, &read) {
        Ok(left) => left,
        Err(()) => {
            unknown.set(true);
            None
        }
    });
    (!unknown.get()).then(|| left.map_or(free, |left| left.min(free)))
}

/// What the memory limit in the cgroup file `path` leaves of it, as text: the limit without the memory in
/// use, of which the files read earlier (`inactive_file`) count as free. Returns an error when
/// the limit is known and usage is unknown.
#[cfg(any(target_os = "linux", test))]
fn left_in_cgroup(path: &str, read: impl Fn(&str) -> Option<String>) -> Result<Option<String>, ()> {
    let Some((dir, file)) = path.rsplit_once('/') else { return Ok(None) };
    let Some(limit) = read(path).and_then(|s| s.trim().parse::<u64>().ok()) else { return Ok(None) };
    let (used, cached) = if file == "memory.max" { ("memory.current", "inactive_file") } else { ("memory.usage_in_bytes", "total_inactive_file") };
    let used: u64 = read(&format!("{dir}/{used}")).and_then(|s| s.trim().parse().ok()).ok_or(())?;
    let cached = read(&format!("{dir}/memory.stat")).and_then(|s| field(&s, cached)).unwrap_or(0);
    Ok(Some(limit.saturating_sub(used.saturating_sub(cached)).to_string()))
}

/// The number after `name` on its line of `text`.
#[cfg(any(target_os = "linux", test))]
fn field(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next() == Some(name) { words.next()?.parse().ok() } else { None }
    })
}

/// The memory a program can still take in bytes (`GlobalMemoryStatusEx`).
#[cfg(windows)]
pub fn free_memory() -> Option<u64> {
    winsafe::GlobalMemoryStatusEx().ok().map(|m| m.ullAvailPhys)
}

/// The memory a program can still take in bytes: the share of the installed memory that `sysctl` prints as
/// free (`kern.memorystatus_level`, in percent). It is what the system itself goes by when memory gets short,
/// so it counts memory in use that macOS can compress.
#[cfg(target_os = "macos")]
pub fn free_memory() -> Option<u64> {
    let out = std::process::Command::new("/usr/sbin/sysctl").args(["-n", "hw.memsize", "kern.memorystatus_level"]).output().ok()?;
    free_share(std::str::from_utf8(&out.stdout).ok()?)
}

/// The bytes that the two lines of `sysctl` give: the installed memory, and how many percent of it are free.
#[cfg(any(target_os = "macos", test))]
fn free_share(out: &str) -> Option<u64> {
    let mut lines = out.lines().map(|line| line.trim().parse::<u64>().ok());
    let (installed, percent) = (lines.next()??, lines.next()??);
    (percent <= 100).then(|| installed / 100 * percent)
}

/// The memory a program can still take is not read on other systems, the web among them.
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub fn free_memory() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn the_free_memory_is_part_of_the_installed_memory() {
        let (free, installed) = (free_memory().unwrap(), crate::physical_memory().unwrap());
        assert!(free > 0 && free <= installed, "{free} of {installed}");
    }

    /// A known Linux memory allowance is at most the installed memory.
    #[cfg(target_os = "linux")]
    #[test]
    fn known_linux_free_memory_is_part_of_the_installed_memory() {
        let installed = crate::physical_memory().unwrap();
        if let Some(free) = free_memory() {
            assert!(free <= installed, "{free} of {installed}");
        }
    }

    #[test]
    fn a_cgroup_leaves_its_limit_without_the_memory_in_use() {
        let files = |list: &'static [(&str, &str)]| move |path: &str| list.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_string());
        let v2 = files(&[
            ("/c/memory.max", "1000\n"),
            ("/c/memory.current", "700\n"),
            ("/c/memory.stat", "anon 400\nfile 300\ninactive_file 200\nactive_file 100\n"),
        ]);
        assert_eq!(left_in_cgroup("/c/memory.max", v2).unwrap().as_deref(), Some("500"));
        let v1 = files(&[("/c/memory.limit_in_bytes", "1000\n"), ("/c/memory.usage_in_bytes", "1200\n"), ("/c/memory.stat", "inactive_file 9\n")]);
        assert_eq!(left_in_cgroup("/c/memory.limit_in_bytes", v1).unwrap().as_deref(), Some("0"));
        assert_eq!(left_in_cgroup("/c/memory.max", files(&[("/c/memory.max", "max\n")])), Ok(None), "no limit");
    }

    /// A readable limit with missing or malformed usage leaves free memory unknown.
    #[test]
    fn cgroup_usage_unknown_is_distinct_from_zero() {
        for (cgroup, limit, usage) in [
            ("0::/c", "/sys/fs/cgroup/c/memory.max", "/sys/fs/cgroup/c/memory.current"),
            ("1:memory:/c", "/sys/fs/cgroup/memory/c/memory.limit_in_bytes", "/sys/fs/cgroup/memory/c/memory.usage_in_bytes"),
        ] {
            let free = |used: Option<&str>| {
                capped_free_memory(2000, cgroup, "", |path| match path {
                    p if p == limit => Some("1000".into()),
                    p if p == usage => used.map(str::to_string),
                    _ => None,
                })
            };
            assert_eq!(free(None), None);
            assert_eq!(free(Some("invalid")), None);
            assert_eq!(free(Some("0")), Some(1000));
            assert_eq!(free(Some("1000")), Some(0));
        }
    }

    #[test]
    fn the_free_share_is_read_from_two_lines() {
        assert_eq!(free_share("51539607552\n50\n"), Some(25_769_803_750));
        for damaged in ["51539607552\n", "51539607552\n101\n", "unknown oid\n50\n", ""] {
            assert_eq!(free_share(damaged), None, "{damaged:?}");
        }
    }
}
