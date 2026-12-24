//! Windows: Preferences › File Handling › Show App Icon Instead of Artwork in File Explorer
//! (`explorerAppIcon`, off by default), kept in the registry value the Explorer thumbnail handler
//! reads ([`setting`], `apps/vectorcraft-thumbnail-handler`). The value is per user, so every
//! VectorCraft installation and settings folder of the user shares it:
//!
//! - a change of the preference while the app runs writes or removes the value;
//! - the app's start writes it when the preference is on, and leaves it as it is when the
//!   preference is off, so starting a second copy with its own settings does not turn it off.
//!
//! After each change of the value Explorer is told to drop its saved thumbnails, with the call
//! Microsoft's thumbnail handler sample makes for that
//! (<https://github.com/microsoft/Windows-classic-samples/blob/main/Samples/Win7Samples/winui/shell/appshellintegration/RecipeThumbnailProvider/Dll.cpp>).
//!
//! `SHChangeNotify` is a C API with no safe binding, hence the scoped `unsafe_code` allowance in
//! [`registry`].

use std::io;
use std::time::{Duration, Instant};

/// The registry value, shared with the thumbnail handler.
#[path = "../../vectorcraft-thumbnail-handler/src/setting.rs"]
mod setting;

/// Where the preference is kept for Explorer: the registry, or a stand-in in the tests.
pub(crate) trait Explorer {
    /// The number the value holds; `None` when it is missing or has another type. An error when it
    /// can't be read.
    fn read(&self) -> io::Result<Option<u32>>;
    /// Writes `value`, or removes the value for `None`.
    fn write(&mut self, value: Option<u32>) -> io::Result<()>;
    /// Tells Explorer to drop its saved thumbnails and ask for them again.
    fn refresh(&mut self);
}

/// The shortest time between two tries of a change the registry refused.
const RETRY: Duration = Duration::from_secs(10);

/// Follows the preference from frame to frame.
#[derive(Default)]
pub(crate) struct Mirror {
    /// The preference in the last frame; `None` before the first one.
    last: Option<bool>,
    /// When to try a refused change again.
    retry: Option<Instant>,
}

impl Mirror {
    /// Once or more per frame, with the preference as it is at `now`: carries a change to
    /// `explorer`. A refused one is tried again in the first frame after [`RETRY`], and its error is
    /// returned once per change.
    pub(crate) fn tick(&mut self, on: bool, now: Instant, explorer: &mut impl Explorer) -> io::Result<()> {
        let started = self.last.is_none();
        let changed = self.last.replace(on) != Some(on);
        let due = if changed { !started || on } else { self.retry.is_some_and(|at| now >= at) };
        if !due {
            return Ok(());
        }
        self.retry = None;
        if let Err(e) = carry(on, explorer) {
            self.retry = Some(now + RETRY);
            if changed {
                return Err(io::Error::new(e.kind(), format!("HKEY_CURRENT_USER\\{}, {}: {e}", setting::KEY, setting::VALUE)));
            }
        }
        Ok(())
    }

    /// How long after `now` a refused change is due for another try, for the app to draw a frame then.
    pub(crate) fn retry_in(&self, now: Instant) -> Option<Duration> {
        self.retry.map(|at| at.saturating_duration_since(now))
    }
}

/// Makes `explorer` show what the preference `on` asks for, with a refresh when that changes it.
fn carry(on: bool, explorer: &mut impl Explorer) -> io::Result<()> {
    if setting::app_icon(explorer.read()?) != on {
        explorer.write(on.then_some(setting::ON))?;
        explorer.refresh();
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) use registry::Registry;

#[cfg(windows)]
#[allow(unsafe_code)]
mod registry {
    use std::io;

    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD};

    use super::setting::{KEY, VALUE};

    /// The current user's registry, at `key`.
    pub(crate) struct Registry {
        key: String,
    }

    impl Default for Registry {
        fn default() -> Self {
            Self::at(KEY)
        }
    }

    impl Registry {
        /// The value in `key`, under `HKEY_CURRENT_USER`.
        pub(super) fn at(key: &str) -> Self {
            Self { key: key.to_owned() }
        }
    }

    impl super::Explorer for Registry {
        fn read(&self) -> io::Result<Option<u32>> {
            match RegKey::predef(HKEY_CURRENT_USER).open_subkey(&self.key).and_then(|key| key.get_raw_value(VALUE)) {
                Ok(value) if value.vtype == REG_DWORD => Ok(<[u8; 4]>::try_from(&*value.bytes).ok().map(u32::from_le_bytes)),
                Ok(_) => Ok(None),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }

        fn write(&mut self, value: Option<u32>) -> io::Result<()> {
            let user = RegKey::predef(HKEY_CURRENT_USER);
            let Some(value) = value else {
                let removed = user.open_subkey_with_flags(&self.key, KEY_SET_VALUE).and_then(|key| key.delete_value(VALUE));
                return match removed {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                    removed => removed,
                };
            };
            user.create_subkey_with_flags(&self.key, KEY_SET_VALUE)?.0.set_value(VALUE, &value)
        }

        fn refresh(&mut self) {
            // SAFETY: SHCNE_ASSOCCHANGED takes no items.
            unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registry value in memory, counting the writes and refreshes.
    #[derive(Default)]
    struct Fake {
        value: Option<u32>,
        writes: usize,
        refreshes: usize,
        /// Writes fail.
        refuse: bool,
        /// Reads fail.
        unreadable: bool,
    }

    impl Explorer for Fake {
        fn read(&self) -> io::Result<Option<u32>> {
            if self.unreadable { Err(io::ErrorKind::PermissionDenied.into()) } else { Ok(self.value) }
        }
        fn write(&mut self, value: Option<u32>) -> io::Result<()> {
            self.writes += 1;
            if self.refuse {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.value = value;
            Ok(())
        }
        fn refresh(&mut self) {
            self.refreshes += 1;
        }
    }

    /// Turning the preference on writes the value and turning it off removes it, each with one
    /// refresh; the frames between them write nothing.
    #[test]
    fn a_change_of_the_preference_is_carried_to_explorer_once() {
        let (mut mirror, mut explorer, now) = (Mirror::default(), Fake::default(), Instant::now());
        for on in [false, false, true, true, true] {
            mirror.tick(on, now, &mut explorer).unwrap();
        }
        assert_eq!((explorer.value, explorer.writes, explorer.refreshes), (Some(setting::ON), 1, 1));
        for on in [false, false] {
            mirror.tick(on, now, &mut explorer).unwrap();
        }
        assert_eq!((explorer.value, explorer.writes, explorer.refreshes), (None, 2, 2));
    }

    /// A start with the preference off keeps the value another copy of the app wrote, and a later
    /// change in this one still removes it.
    #[test]
    fn a_start_with_the_preference_off_leaves_the_value() {
        let (mut mirror, now) = (Mirror::default(), Instant::now());
        let mut explorer = Fake { value: Some(setting::ON), ..Fake::default() };
        mirror.tick(false, now, &mut explorer).unwrap();
        mirror.tick(false, now + RETRY, &mut explorer).unwrap();
        assert_eq!((explorer.value, explorer.writes), (Some(setting::ON), 0));
        mirror.tick(true, now, &mut explorer).unwrap();
        assert_eq!((explorer.writes, explorer.refreshes), (0, 0), "Explorer already shows the icon");
        mirror.tick(false, now, &mut explorer).unwrap();
        assert_eq!((explorer.value, explorer.refreshes), (None, 1));
    }

    /// A start with the preference on writes a value that is missing or not the one the handler
    /// takes, and leaves the right one.
    #[test]
    fn a_start_with_the_preference_on_restores_the_value() {
        for (found, writes) in [(None, 1), (Some(0), 1), (Some(setting::ON), 0)] {
            let mut explorer = Fake { value: found, ..Fake::default() };
            Mirror::default().tick(true, Instant::now(), &mut explorer).unwrap();
            assert_eq!((explorer.value, explorer.writes, explorer.refreshes), (Some(setting::ON), writes, writes), "{found:?}");
        }
    }

    /// A refused write is reported once, without a refresh, and tried again every [`RETRY`] until it
    /// is taken.
    #[test]
    fn a_refused_write_is_reported_once_and_tried_again() {
        let (mut mirror, now) = (Mirror::default(), Instant::now());
        let mut explorer = Fake { value: Some(setting::ON), ..Fake::default() };
        mirror.tick(true, now, &mut explorer).unwrap();
        explorer.refuse = true;
        let refused = mirror.tick(false, now, &mut explorer).unwrap_err().to_string();
        assert!(refused.contains(setting::VALUE), "names the value: {refused}");
        mirror.tick(false, now, &mut explorer).unwrap();
        assert_eq!(explorer.writes, 1, "not tried in every frame");
        assert_eq!(mirror.retry_in(now), Some(RETRY));
        assert_eq!(mirror.retry_in(now + RETRY / 2), Some(RETRY / 2));
        mirror.tick(false, now + RETRY, &mut explorer).unwrap();
        assert_eq!((explorer.value, explorer.writes, explorer.refreshes), (Some(setting::ON), 2, 0));
        explorer.refuse = false;
        mirror.tick(false, now + RETRY * 2, &mut explorer).unwrap();
        assert_eq!(mirror.retry_in(now + RETRY * 2), None);
        mirror.tick(false, now + RETRY * 3, &mut explorer).unwrap();
        assert_eq!((explorer.value, explorer.writes, explorer.refreshes), (None, 3, 1));
    }

    /// A value that can't be read is not taken for a missing one: turning the preference off reports
    /// the error, and the next try removes the value.
    #[test]
    fn an_unreadable_value_is_reported_and_tried_again() {
        let (mut mirror, now) = (Mirror::default(), Instant::now());
        let mut explorer = Fake { value: Some(setting::ON), ..Fake::default() };
        mirror.tick(true, now, &mut explorer).unwrap();
        explorer.unreadable = true;
        assert!(mirror.tick(false, now, &mut explorer).is_err());
        explorer.unreadable = false;
        mirror.tick(false, now + RETRY, &mut explorer).unwrap();
        assert_eq!((explorer.value, explorer.refreshes), (None, 1));
    }

    /// Turning the preference back before a refused write is tried again leaves nothing to write.
    #[test]
    fn a_change_back_ends_the_retries() {
        let (mut mirror, now) = (Mirror::default(), Instant::now());
        let mut explorer = Fake { refuse: true, ..Fake::default() };
        assert!(mirror.tick(true, now, &mut explorer).is_err());
        mirror.tick(false, now, &mut explorer).unwrap();
        explorer.refuse = false;
        mirror.tick(false, now + RETRY, &mut explorer).unwrap();
        assert_eq!((explorer.value, explorer.writes, explorer.refreshes), (None, 1, 0));
    }

    /// The registry value is written, read and removed, removing it twice is no error, and a value
    /// of another type reads as missing. The key is a scratch one under the current user's hive.
    #[cfg(windows)]
    #[test]
    fn the_registry_value_is_written_read_and_removed() {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        let key = format!("Software\\VectorCraftTest-explorer-icons-{}", std::process::id());
        let user = RegKey::predef(HKEY_CURRENT_USER);
        let mut registry = Registry::at(&key);
        assert_eq!(registry.read().unwrap(), None);
        registry.write(None).unwrap();
        registry.write(Some(setting::ON)).unwrap();
        assert_eq!(registry.read().unwrap(), Some(setting::ON));
        registry.write(None).unwrap();
        registry.write(None).unwrap();
        assert_eq!(registry.read().unwrap(), None);
        user.create_subkey(&key).unwrap().0.set_value(setting::VALUE, &"1").unwrap();
        let text = registry.read();
        user.delete_subkey_all(&key).unwrap();
        assert_eq!(text.unwrap(), None);
    }
}
