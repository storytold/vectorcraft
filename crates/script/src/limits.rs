//! The limits of a run, which are VectorCraft's own.

/// The most bytes of source a run takes, as a file or as `source`.
pub const MAX_SOURCE_BYTES: usize = 8 << 20;

/// The instructions a run may execute when `maxFuel` is left out.
pub const DEFAULT_FUEL: u64 = 1_000_000_000;

/// The largest `maxFuel`.
pub const MAX_FUEL: u64 = 100_000_000_000;

/// The instructions one slice of a run executes before the interface draws again.
pub const SLICE_FUEL: u64 = 500_000;

/// The heap one run may use.
#[cfg(not(target_arch = "wasm32"))]
pub const HEAP_BYTES: usize = 256 << 20;

/// The heap one run may use in a wasm build.
#[cfg(target_arch = "wasm32")]
pub const HEAP_BYTES: usize = 128 << 20;

/// The most `vc.run` calls and getter reads of one run.
pub const MAX_HOST_CALLS: u64 = 2_000_000;

/// The objects a run may make before it is asked to continue or stop.
pub const GROWTH_OBJECTS: u64 = 100_000;

/// The bytes of new document data a run may keep before it is asked to continue or stop.
pub const GROWTH_BYTES: u64 = 512 << 20;

/// How many times a person may let a run go past its growth allowance; each time adds one more.
pub const MAX_CONTINUES: u32 = 8;

/// The most `vc.log` entries of one run.
pub const MAX_LOG_LINES: usize = 10_000;

/// The most bytes of `vc.log` entries of one run.
pub const MAX_LOG_BYTES: usize = 4 << 20;

/// The most bytes of `args` given to one run, as JSON.
pub const MAX_ARGS_BYTES: usize = 1 << 20;

/// The shortest run time between two ScriptUI `update()` calls that each end the slice, so the app
/// draws the window (VectorCraft's own value, about one frame).
pub const UPDATE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);

/// The `vc.run` calls one slice makes before the interface draws again.
pub const SLICE_HOST_CALLS: u32 = 256;

/// The bytes that may cross between a script and the host in one run.
pub const MAX_BRIDGE_BYTES: u64 = 4 << 30;

/// The most files a run's report names in `written`; past them the report has `writtenMore`.
pub const MAX_WRITTEN: usize = 4096;

/// The version `vc.api.version` gives.
pub const API_VERSION: &str = "1.0";

/// The features `vc.api.has` knows.
pub const API_FEATURES: &[&str] = &["run", "document", "commands", "log", "args", "console", "dialogs", "dollar", "scriptui"];

/// The most commands a run's report lists in `slowestCommands`.
pub const SLOWEST_COMMANDS: usize = 5;

/// The most bytes of source maps ([`include::SourceMap::bytes`]) a named engine keeps from its
/// earlier runs.
pub const KEPT_MAP_BYTES: usize = 8 << 20;

/// The most sources whose SHA-256 a named engine keeps.
pub const MAX_ENGINE_CODE: usize = 1024;
