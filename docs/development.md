# Development

> **Last updated:** 2026-12-08 · **Change:** Tamil: Noto Sans Tamil is a `demand` web font, and the Tamil font names are in the script font list; previously: Fonts: the interface font stack is the framework's, set up by `ui_fonts()` and installed by `embed::install`; `theme::install_fonts` is gone and the `interface-fonts` feature changes nothing.
> **Last updated:** 2026-11-12 · **Change:** Tests canonicalize temporary roots and normalize Windows verbatim prefixes before comparing preset refusal paths or probing a case-variant script folder (#6860); production access checks unchanged.
> **Last updated:** 2026-11-12 · **Change:** minor (clipboard failure helper follows its Linux/BSD and test callers; previously: Hindi catalog and zero/one plural rule; desktop Devanagari fallback and optional craft-fonts UI face; native review pending).
> **Last updated:** 2026-11-01 · **Change:** Linux: Automatic Linux Display Server opens the window through XWayland when a pen is attached on a Wayland session, so the pen draws (#4967); `VECTORCRAFT_NATIVE_WAYLAND=1` keeps Wayland unless Linux Display Server is set to X11.
> **Last updated:** 2026-10-31 · **Change:** files opened while the app runs open in its window on Windows and Linux (#4892); `--new-instance`.
> **Last updated:** 2026-10-29 · **Change:** Linux clipboard: the Flatpak on GNOME copies and pastes text through the core Wayland protocol.
> **Last updated:** 2026-10-29 · **Change:** Linux clipboard: a clipboard that can't be opened is retried with a growing wait and logged once.
> **Last updated:** 2026-10-25 · **Change:** Linux Wayland drag-and-drop note names eframe 0.37 (still on winit 0.30).
> **Last updated:** 2026-10-23 · **Change:** Tests: cargo xtask test, one integration-test binary per crate, the dev profile's debug info.
> **Last updated:** 2026-10-21 · **Change:** the interface faces as vectorcraft-ui-egui's `interface-fonts` feature, and `theme::install_fonts` for an embedder that draws the panels itself.
> **Last updated:** 2026-10-21 · **Change:** leaving out the bundled fonts with the egui panels (vectorcraft-ui-egui's and vectorcraft-mcp's `bundled-fonts` features).
> **Last updated:** 2026-10-14 · **Change:** leaving out the bundled fonts (`bundled-fonts` feature).
> **Last updated:** 2026-10-14 · **Change:** document-font registration for all explicitly supplied faces.

## Current workspace requirements (2026-12-22)

The workspace manifest specifies Rust 1.100 and edition 2024.
[`rust-toolchain.toml`](../rust-toolchain.toml) selects the stable
channel with rustfmt, Clippy and the WebAssembly target. rustup does not update an
installed stable by itself: run `rustup update stable` after a Rust release, so that
your build and lints match the CI gate, which installs the newest stable in each run.
[`Cargo.toml`](../Cargo.toml) declares egui and eframe 0.37 and the
shared library and UI dependency revisions. The committed
[`Cargo.lock`](../Cargo.lock) records the resolved dependency set.
Use those files as the authority for the source checkout; older revision
notes in this guide describe the configuration at the time of those changes.

## Web build

`apps/vectorcraft-web` runs the same `VectorcraftApp` in the browser through eframe's web runner. The renderer is wgpu: WebGPU where the browser has it, WebGL2 otherwise. It is Rust only; the only JavaScript is the glue wasm-bindgen generates.

```sh
brew install trunk                 # or: cargo install trunk --locked
rustup target add wasm32-unknown-unknown
cd apps/vectorcraft-web
trunk build --release              # writes ../../dist/web (index.html, .js glue, .wasm)
trunk serve --release              # dev server on http://127.0.0.1:8766
```

What the web build needs: `trunk`, the `wasm32-unknown-unknown` target and `cargo`, nothing else (no
POSIX shell, so it works the same on Windows). Optionally, `CRAFT_FONTS_DIR` set to an absolute
craft-fonts checkout adds the fonts the site serves beside the wasm: Trunk's `post_build` hook runs
`cargo xtask web-fonts`, which copies them into `dist/web/fonts/` (it does nothing without
`CRAFT_FONTS_DIR`, and skips with a warning any listed face an older checkout lacks). See
[Arabic fonts and the web build](#arabic-fonts-and-the-web-build).

Any static file server works for `dist/web`, for example `python3 -m http.server 8766` inside that directory. The release `.wasm` is about 17.5 MB, or 7.1 MB gzipped, so serve it with compression.

On `wasm32-unknown-unknown`, the binary selects the random source for PDF encryption and the
script engine. The web app, its separately built plug-in worker and the web panels enable
`getrandom/wasm_js`. An engine embedder can supply its own [getrandom backend](https://docs.rs/getrandom/0.4.3/getrandom/#custom-backend)
instead. Encrypted export fails if secure randomness is unavailable.

URL flag: `?webgl` forces the WebGL2 backend.

How the web shell (`apps/vectorcraft-web/src/web.rs`) differs from desktop:

- **Open** sets `Services::open_async`, which shows `rfd::AsyncFileDialog`. The bytes arrive in `Services::inbox`, which the app drains every frame.
- **Save / Save As / Export** go through `Services::download`: a Blob, an object URL and a temporary `<a download>`, all created from Rust. There is no save dialog, so the suggested name becomes the download name.
- **Hosted by a page** (`?host=parent` in an `<iframe>`, or `data-host="page"` on the canvas; `apps/vectorcraft-web/src/host.rs`): the page opens files in the app and gets what it saves and exports instead of downloads, by the host messages every Craft app's web build speaks (`craft-web-host`, storytold/craft-libs#358). The protocol for page authors is [web-embed.md](web-embed.md).
- **Drag-and-drop:** `WebShell` takes the frame's `dropped_files` before the app sees them, reads each with `DroppedFile::bytes_async` and pushes the bytes into the inbox (files to be placed on a canvas go to `Services::place_inbox` with their `place::DropAt`: the document they were dropped on, by uid, and the point; `VectorcraftApp::drop_target` decides from the position the page's drag events give). Desktop drags carry no position (winit 0.30 reports none, and the pointer position egui last had is stale), so the desktop app decides by kind: documents open, pictures and text are placed in the middle of the view. On the web and the desktop, swatch and graphic style libraries, Libraries panel files, presets, plug-ins and shortcut sets open wherever they are dropped, as File › Open opens them (`io::opens_as`). A file that arrives after another document became active still lands in its own document, which becomes active again; if that document closed meanwhile, the file is not placed and the status bar says so. (The app's synchronous drop path is compiled out on wasm32.)
- **Pen and touch input** (`apps/vectorcraft-web/src/pencil.rs`): the shell reads pen and finger Pointer Events itself, in the capture phase on the window, before eframe's touch and pointer handlers (which can't tell a pen from a finger and see each touch twice, as a pointer and as a touch event). Mouse and trackpad events stay eframe's, as do finger events until the first pen contact, preserving eframe's touch-only keyboard path. Pen buttons and event modifiers follow eframe's mappings. A pen drives egui's pointer and is a touch contact whose force is the pen's pressure; its coalesced events (an Apple Pencil reports up to 240 a second) reach the tool one by one with their pressure, pen tilt, barrel rotation and stylus wheel (`canvas::frame_moves`) when the device and browser expose those readings; holding it still opens the context menu (egui's long touch) and drops the tool's press. Fingers are touch contacts (pinch, two-finger pan, the undo and redo taps); the first one also drives the pointer, so it taps panels and menus. Once a pen has been seen in this page session (reset by reloading; no persistent storage), a finger never presses a tool on the canvas (`touch::finger_navigates_only`), and a pen landing cancels the fingers already down (palm rejection). The page itself doesn't scroll, zoom or select under touch (`touch-action: none`, `overscroll-behavior`), and the canvas stays inside the safe areas.
- **Shortcuts the browser also has** (`apps/vectorcraft-web/src/keys.rs`): many of the app's Cmd and Ctrl chords are the browser's too (`Cmd+=`, `Cmd+-` and `Cmd+0` zoom the page, `Cmd+Z` undoes in the browser, in Safari Undo Close Tab, `Cmd+[` goes back, `Cmd+F` finds), and eframe lets most of them through. A capture listener on the window cancels the browser's action for a press the keymap in effect binds, the user's own shortcuts included (`shortcuts::runs_a_shortcut`, matched as the dispatcher matches it); egui still gets the key and runs the command. It acts only while the canvas or eframe's text input has the keyboard, and never on a plain or Shift press, an AltGr press (Windows reports it as Ctrl and Alt) or an IME's keys, which type; Cut, Copy and Paste stay the browser's, whose clipboard events carry the text, and so does Reload. Browsers keep a few chords from every page, which never reach it (Safari's `Cmd+L`, so New Layer's shortcut does nothing there; Chrome's `Cmd+T`, `Cmd+W`, `Cmd+N`): those still go to the browser. While the app has the keyboard, the page-zoom keys zoom the canvas instead; Preferences › User Interface › UI Scaling and the browser's View menu still scale the interface.
- **Data Recovery** keeps its copies in `localStorage` (`vectorcraft-recovery/<area>/<name>`, shared by the site's tabs), so tabs can't lock their areas the way desktop apps lock a folder (`RecoveryStore::lock`). Each tab holds its area with a heartbeat it refreshes every minute and, where the browser has Web Locks (secure pages: `https://` or localhost), with a Web Lock named after the area (`apps/vectorcraft-web/src/locks.rs`, through `js_sys::Reflect` since web-sys has them only as an unstable API). The browser releases the lock only when the tab is gone, not while its timers are paused in the background, which a heartbeat can't tell apart (#367). `navigator.locks.query()` is asynchronous, so the shell keeps a snapshot refreshed every 10 seconds (taken once before the first frame); a snapshot older than a minute counts every area as held. An area is offered as a crash's leftovers only when no tab holds its lock and its heartbeat is older than three intervals. Without Web Locks a paused tab can still be taken for gone; it repairs that when it resumes: its next heartbeat (or recovery save) writes again the copies missing from its area, and a heartbeat newer than the one the other tab wrote taking the area over makes the area running again for that tab.
- **Losing the graphics (#369):** the browser can drop the page's WebGPU device or WebGL context (a GPU reset, a driver update, too many tabs on the GPU; or a script calling `device.destroy()` / `WEBGL_lose_context.loseContext()`). The app goes on without it, so the shell watches for it: wgpu's device-lost callback for WebGPU, the canvas's `webglcontextlost` event for WebGL2. Both report to a `graphics::GraphicsLoss`, and the next frame of `WebShell::logic` handles it:
  1. `VectorcraftApp::graphics_lost` writes Data Recovery copies of the modified documents at once (to browser storage, also when Data Recovery is turned off).
  2. The shell puts a fresh `<canvas>` in place of the dead one (a canvas whose WebGL context is lost can't get another) and starts the same `WebRunner` again on it, with new graphics and a new egui context, handing over the same `VectorcraftApp`: documents, undo history, selection and panels stay as they were. Its `Services` are made again for the new context, and the status bar says the graphics were restarted.
  3. Textures belong to the egui context they were uploaded to. The app notices the new context (`VectorcraftApp::adopt_context`) and uploads everything again: fonts and theme, the canvas, the place cursor's thumbnails, and every per-thread texture cache (thumbnails, previews, font samples), which are `graphics::TexCache`s for that reason. A new texture cache must be a `TexCache` (or live in the context's `ctx.data`), or it shows stale or wrong pictures after a restart.
  4. If no new graphics can be had (no adapter, WebGL blocked after repeated losses) or the graphics were lost more than three times, the shell gives up: the dead canvas is removed, the app lets go of its recovery area but not its copies (`recovery::leave`: its heartbeat and Web Lock go, so the reloaded page offers the copies at once). The Web Locks are started once, before the first frame, and kept across graphics restarts, so a restarted tab stays the owner of its area and the page says to reload.

  To try it, in the browser console: for WebGL2 (`?webgl`), `document.querySelector('canvas').getContext('webgl2').getExtension('WEBGL_lose_context').loseContext()`. For WebGPU, keep the device the page creates (wrap `GPUAdapter.prototype.requestDevice` before the page loads) and call its `destroy()`.

  The desktop app can't make a new device for its window (eframe can't), so on a lost device (a driver reset) it logs the reason, writes the recovery copies, and says in the status bar to save and restart. Once the copies are written, closing the window skips the Save Changes question, which it can't show: the next launch offers the changes back.
- **No control server:** browsers can't listen on TCP. To automate the web build, drive headless Chrome with `--remote-debugging-port`.
- Quick smoke test: `"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless=new --enable-unsafe-webgpu --screenshot=web.png --window-size=1440,900 --virtual-time-budget=15000 http://127.0.0.1:8766/` (headless Chrome on macOS gets a real WebGPU adapter).

## Desktop graphics processor

The canvas is rasterized on the CPU (`vectorcraft-render`, vello_cpu); the GPU (wgpu, through eframe) only composites the canvas texture and draws the UI, so any GPU that can show the window will do. The desktop app picks the window's adapter itself (`apps/vectorcraft/src/gpu.rs`, eframe's `native_adapter_selector`) and logs every adapter it found and the one it uses.

- **Order:** adapters that report they can't present to the window are never tried; then the one `WGPU_ADAPTER_NAME` names; hardware before software (llvmpipe, WARP); the native backends (Vulkan, Metal, DX12) before OpenGL; with Automatic, the GPU the Wayland compositor draws with, then the GPU that drives a display, and among those the one that drives the primary display; then the power preference; then a GPU's DX12 adapter before its Vulkan one (Intel's Vulkan driver made the whole window flicker black, #545), keeping the system's order among equals.
- **Windows backends:** Direct3D 12. OpenGL is listed beside it only when a start leaves an adapter out (a crash or a failed restart), when `WGPU_ADAPTER_NAME` names an adapter, or when Direct3D 12 lists no hardware adapter (Windows 7, or a GPU without a Direct3D 12 driver, which then draws through OpenGL rather than on the CPU with WARP): wgpu's OpenGL backend keeps a hidden window whose thread pumps no messages, and the app hung on a switch to another input language (#4150, gfx-rs/wgpu#10504). Vulkan isn't started at all unless `WGPU_BACKEND` asks for it (`WGPU_BACKEND=vulkan`): creating a Vulkan instance loads every installed Vulkan driver into the process, and a faulty one (Intel's `igvk64.dll`, #806) crashed the app before its window appeared. After a start that crashed while it listed the Direct3D 12 adapters, later starts list OpenGL's alone (see the crash bullet below).
- **The GPU that drives the display.** A GPU without a monitor is the wrong one even when it says it can show the window: on a desktop with a Ryzen's integrated GPU (no monitor) and an NVIDIA card driving both monitors, power saving picked the integrated GPU, Windows had to present every frame across adapters, and the integrated GPU's driver reset under that: the graphics device was lost, or the desktop's compositor went down and every monitor stayed black for minutes (pdfcraft#378). So Automatic asks the system which GPU drives which display and puts that GPU first; the power preference only orders the rest, and decides alone where the system can't say.
  - **Windows:** `EnumDisplayDevices` (the display devices attached to the desktop, and the primary one), through the `winsafe` crate; the PCI ids in each device id are matched against wgpu's adapters. The registry doesn't tell a user which adapter drives a display, and WMI reports a resolution for a GPU without a monitor, so neither is used.
  - **Linux:** the connected connectors in `/sys/class/drm` and their cards' PCI ids; a built-in panel (`eDP`, `LVDS`, `DSI`) counts as the primary display.
  - **macOS**, OpenGL adapters (no device id) and Metal (no ids at all): no match, so the power preference decides as before.
  - The log's first lines list the display GPUs (`display GPUs (PCI vendor:device): 10de:2204 (primary)`), every adapter with whether it drives a display, and the one drawn on and why (`drawing on NVIDIA GeForce RTX 3090 (Dx12, DiscreteGpu): it drives the primary display`). That is the first thing to look for in a black-window report.
- **Preferences › Performance › Graphics Processor** (`gpuPreference`): `automatic` (the default), `lowPower` (Power Saving, the integrated GPU) or `highPerformance` (the discrete GPU). The adapter is chosen when the window opens, so a change applies after a restart. Power Saving and High Performance are the user's own choice and order by kind alone, without looking at the displays; so does `WGPU_POWER_PREF`.
  - **Automatic on Windows and macOS** is the GPU that drives the primary display, then power saving: the system shows frames from any GPU, and presenting frames rendered on a discrete GPU through the integrated one made the window flicker on some hybrid laptops (#306). On a hybrid laptop the integrated GPU drives the panel, so both rules agree.
  - **Automatic under Wayland** puts the GPU the compositor draws with first: the compositor names it (the `main_device` of its linux-dmabuf feedback, protocol version 4; `apps/vectorcraft/src/compositor_gpu.rs`), and the log says `the compositor draws with 10de:25ac`. Which GPU drives a display only stands in for that, and can be wrong: on a hybrid laptop whose Hyprland ran on the NVIDIA GPU (`AQ_DRM_DEVICES`), the panel rule picked the Intel GPU behind the built-in panel, and the compositor showed nothing it drew, with no error, so neither the restart nor the first-frame watch below noticed. A compositor that doesn't say (linux-dmabuf older than version 4), or names a GPU no adapter matches, leaves the rules below in charge.
  - **Automatic on Linux and the BSDs** is the GPU that drives the panel or a monitor, then the system's order: Mesa's Vulkan device-select layer puts the GPU the desktop runs on first (the integrated one on hybrid laptops; `DRI_PRIME` and `MESA_VK_DEVICE_SELECT` steer it). A Wayland compositor may not accept frames from another GPU: on a desktop whose compositor ran on an NVIDIA GPU, rendering on the Ryzen's integrated GPU made KWin end the window's connection ("importing the supplied dmabufs failed") and 0.5.0 crashed at startup (#502).
  - 0.5.0 saved `powerSaving`, its default, for everyone; it reads as `automatic`.
- **If the window fails on its adapter while starting up** (an error from wgpu, or a panic inside wgpu or egui-wgpu during the first frames), the app starts again without that adapter and tries the next one, telling which in the status bar; the run that failed keeps its log as `vectorcraft.1.log`. On Unix the new app replaces the process (an AppImage stays mounted); on Windows it starts beside it. Adapters are told apart by backend and PCI ids, or by name where the backend reports no ids (Metal lists every GPU of a dual-GPU Mac as `0000:0000`, #651). The adapters left out travel in `VECTORCRAFT_GPU_SKIP` (`backend:vendor:device`, such as `Vulkan:1002:164e`), one more on each restart, so the restarts end. When no adapter is left, the app logs why and exits with an error instead of panicking.
- **If no graphics adapter can show the window at all** on Linux or a BSD, the app starts once more on Mesa's software renderer (llvmpipe, through `LIBGL_ALWAYS_SOFTWARE=1`), which draws on the CPU and is slower, and says so in the status bar. That covers every adapter left out by the restarts above, and a GPU whose driver offers none of the backends wgpu draws with: Vulkan, OpenGL 3.3 or OpenGL ES 3.0. Intel's Ironlake graphics (PCI id `8086:0046`, in a ThinkPad T510) has OpenGL 2.1 alone, so wgpu started no backend and the window failed with `Failed to create surface for any enabled backend: {}` (#2654). The software start carries `VECTORCRAFT_GPU_SOFTWARE`, so it happens once; when it fails too, or when `WGPU_BACKEND`, `WGPU_ADAPTER_NAME` or `LIBGL_ALWAYS_SOFTWARE` is set, the app exits with an error that names the backends the driver needs. On a laptop with a second GPU, choosing that GPU in the firmware settings may give a driver with one of these backends.
- **If Metal lists no graphics adapter that can show the window** on macOS, the app starts once more with eframe's OpenGL renderer, which draws through the system's OpenGL, and says so in the status bar. Metal is wgpu's only backend on macOS, so a GPU without Metal support (an AMD Radeon HD 6770M under a patched macOS 15, #11042) or a virtual machine without Metal lists `0 adapters`. That start also carries `VECTORCRAFT_GPU_SOFTWARE`, so it happens once; when it fails too, or when `WGPU_BACKEND` or `WGPU_ADAPTER_NAME` is set, the app exits with an error saying the window needs Metal or OpenGL.
- **If the window's first frame never reaches the screen** within 20 seconds of the app being created (the files named at the start opened), the adapter counts as hanging and the app starts again without it in the same way (#964: High Performance on a hybrid laptop left the app running in the background with no window and nothing in the log). A window minimized at the start isn't counted. When the processor that hung was chosen in Preferences, the status bar points to Automatic.
- **If the app crashes while the window starts**, as when Intel's Direct3D 12 driver (`igd12umd64.dll`) ended 0.9.0 before its window appeared on an Intel UHD Graphics 605 (#2243), no code in the process runs to start it again, so the next start leaves the adapter out. Each start writes `graphics-start.json` in the log folder before the graphics start and adds the adapter once one is picked; when the first frame reaches the screen or the app ends without crashing, the start is cleared from the file. A start that finds an earlier start still recorded there logs the adapter, leaves it out and shows a note in the status bar. When the crash came while the adapters were being listed (wgpu's Direct3D 12 backend creates a device on each GPU to list it), the next start lists OpenGL's adapters alone; on macOS, where wgpu has no OpenGL adapters, it lists them all. Later starts keep leaving them out until the app version or Preferences › Performance › Graphics Processor changes, a start shows its first frame on the adapter that crashed, or no adapter is left that can show the window. `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` choose regardless of the file: a start with `WGPU_BACKEND=dx12` tries Direct3D 12 again, and when its first frame appears, the crash is cleared. A process ended from outside during the start (Task Manager, `kill`) counts as a crash. Runs without preferences (`VECTORCRAFT_NO_PREFS`) record nothing, and a start made while another copy of the app is starting neither reads nor writes the file.
- **To recover from a Graphics Processor choice that doesn't work** without editing files: start once with `WGPU_POWER_PREF=low` (or `WGPU_ADAPTER_NAME=…`), which overrides the preference for that start while settings still save, and set Graphics Processor back to Automatic. `VECTORCRAFT_NO_PREFS=1` also starts without it, but saves nothing.
- **Power Saving on Windows.** Power Saving prefers an integrated GPU for rendering. With Direct3D 12, adapter discovery can still load a discrete GPU's driver before VectorCraft chooses the renderer. Help › About shows which adapter draws the window. To check whether the discrete GPU stays awake, check its power state after startup. [Direct3D 12 adapter discovery](https://github.com/gfx-rs/wgpu/issues/9932)
- **Environment variables** for when the choice still goes wrong, all read at startup and stronger than the preference:
  - `WGPU_POWER_PREF`: `low`, `high` or `none` (the system's order).
  - `WGPU_ADAPTER_NAME`: part of an adapter's name, any case (`WGPU_ADAPTER_NAME=nvidia`, `=radv`, `=intel`); the names are in the log.
  - `WGPU_BACKEND`: the backends to use, such as `vulkan`, `dx12`, `metal` or `gl`.
  - `WGPU_VALIDATION_INDIRECT_CALL=1`: turns wgpu's check of indirect draw arguments back on. VectorCraft draws nothing indirectly and turns it off, since the compute shader it needs fails to compile on some drivers (#651).
  - On Linux with Mesa, `MESA_VK_DEVICE_SELECT=10de:2f04!` (vendor:device as `vulkaninfo --summary` or `lspci -nn` show it) leaves only that GPU to Vulkan, and `DRI_PRIME=1` picks the other GPU.
- Help › About and the control channel's `ui.inspect` (`graphicsAdapter`) show the adapter in use, and the app logs it at startup.
- **How frames reach the display.** By default the window presents with `autovsync` and lets the display queue one frame. With `autovsync`, wgpu uses relaxed vsync (FifoRelaxed, which tears a frame that arrives late) where the driver offers it, else vsync (Fifo). For a launch, `--present-mode` (or `VECTORCRAFT_PRESENT_MODE`) sets the present mode to `fifo` (vsync), `autovsync` or `novsync` (wgpu uses Immediate, else Mailbox, else Fifo, whichever the driver offers), and `--frame-latency` (or `VECTORCRAFT_FRAME_LATENCY`) sets the frames the display may queue, `1` to `3`. A flag overrides its variable, and a value that is not one of these stops the app with a message. On Windows and Linux, a launch with either one set opens its files in a new window, as with `--new-instance`, instead of handing them to a running VectorCraft. At startup the log records what the app asks the window surface for, for example `requested window surface: autovsync, frame latency 2 (override)`. The driver chooses the mode that `autovsync` and `novsync` resolve to and may clamp the latency, and on macOS egui uses at least 2 frames while the window is being resized. When a Mac draws with the OpenGL renderer because Metal lists no adapter that can show the window, `novsync` turns vsync off, `fifo` and `autovsync` keep it on, and the frame latency does not apply. The code is `apps/vectorcraft/src/presentation.rs`.
- **Preferences › Performance › Low-Latency Drawing** (`lowLatencyDrawing`, off by default) presents with `novsync` and is read when the app starts, so a change applies after a restart. The present mode comes from `--present-mode` first, then `VECTORCRAFT_PRESENT_MODE`, then this preference, then the default (`autovsync`); `--frame-latency` and `VECTORCRAFT_FRAME_LATENCY` still set the latency with it on. The log names where the mode came from: `requested window surface: novsync (preference), frame latency 1`. Whenever the window presents without vsync (`novsync`, from the preference or an override), frames start at most 240 times a second (about 4.17 ms apart); with vsync the display paces them and no cap applies.

## Logs

The desktop app writes its `log` records to standard error and to `logs/vectorcraft.log` next to the preferences (Linux `$XDG_CONFIG_HOME/vectorcraft/logs/`, by default `~/.config/vectorcraft/logs/`; macOS `~/Library/Application Support/VectorCraft/logs/`; Windows `%APPDATA%\VectorCraft\logs\`). A start launched from a desktop menu or the Dock has no terminal, so this file is what to attach to a bug report: the graphics adapter in use, a lost graphics device, panics the engine's guard recovered from and clipboard formats that couldn't be made land there. Every panic, on any thread, is logged as `VectorCraft internal error: <message> (at <file>:<line>, thread <name>)`, and its backtrace is appended to `crash-<days since 1970>.log` in the same folder. An entry that would take that file past 512 KiB renames it to `crash-<days since 1970>.1.log` first, in place of the one before it, so a day has up to two files. A file can grow past 512 KiB while another instance renames or shortens a crash log. A panic with the message, place and thread of one of the last 32 logged is logged again only when a minute has passed or a new day's crash log starts. Each launch moves the previous log to `vectorcraft.1.log` (and that one to `vectorcraft.2.log`), so the log of a run that crashed survives the next start. A launch that starts while another VectorCraft still writes `vectorcraft.log` leaves that file alone and writes `vectorcraft-<pid>.log` instead. The file stops growing at 16 MiB. `--version` writes no file, and runs with `VECTORCRAFT_NO_PREFS` log to standard error only.

By default VectorCraft's own crates log at `info` and everything else at `warn`. `RUST_LOG` replaces that with env_logger-style directives, for example `RUST_LOG=debug`, `RUST_LOG=warn,vectorcraft_render=trace` or `RUST_LOG=info,wgpu_core=warn`; a directive ending in `*` covers every target starting with it (`vectorcraft*=debug`). The logger is `apps/vectorcraft/src/logging.rs`. `vectorcraft-cli mcp` has its own logger, which sends records to the MCP client (`docs/mcp.md`).

When the interface thread stays in one part of a frame for 3 s (VectorCraft's own value), a watching thread writes a hang report to the log and to `logs/hang-report-<process id>.txt`, which the process keeps locked. The report gives the part of the frame (the input hook, the app's logic, the interface, or the renderer after a frame in which any window had input), a system clipboard read or write in progress, a file dialog that macOS is still opening, the last 8 different command ids (a command run again moves to the end of the list), the times of the last 16 frames (the app's work, the work and drawing without the wait for the display, and the time from the end of a main window frame with input to the start of the next, which includes that wait; floating windows are drawn within the app's work), whether the last drawn frame built the accessibility tree for a screen reader or another program, whether the graphics device was lost, the platform, the window system (Wayland, X11, AppKit, Win32, other or unknown), `XDG_CURRENT_DESKTOP`, `XDG_SESSION_TYPE`, whether the app runs in a Flatpak, the graphics adapter, the present mode and frame latency the app asks the window surface for, the session's running time and how many documents are open. It holds no document contents, file paths or command parameters, and no native stack. The time after a frame that minimizes or hides the main window, or starts moving or resizing it, is not timed, and neither is an in-line file dialog (Windows and Linux) or an open menu of the macOS menu bar. On macOS the time the system takes to open a file dialog is timed, and the time the dialog then stays open is not. When the interface answers again, the log records after how long and the file is removed. A file that no process holds locked at a later launch was left by a session that was closed while it did not answer (a locked one belongs to another instance and is left alone): that launch writes the report to the log, moves the file to `logs/hang-report.1.txt` (older abandoned reports beyond the newest 16 are removed) and, unless another start-up message is showing, says so in the status bar. Help › Copy Troubleshooting Info (`help.copyTroubleshootingInfo`) copies the platform facts, the recent commands and frame times, and the hang reports of this session and the last one, for a bug report. The watch is `apps/vectorcraft/src/hang_watch.rs`; the marks it reads are `crates/ui-egui/src/hang_beacon.rs`.

## Environment variables (desktop app)

| Variable | Effect |
|---|---|
| `VECTORCRAFT_CONTROL_PORT` | Same as `--control <port>`, which overrides it; 0 picks a free port, and a value that isn't a port from 0 to 65535 stops the app. Both need a folder to read from and one to write to, or neither while the person lets agents use files outside their folders ([Confining file access](control-protocol.md#confining-file-access)) |
| `VECTORCRAFT_IN_WINDOW_MENUS` | Any value but empty or `0`: same as `--in-window-menus` (see [macOS: the menu bar](#macos-the-menu-bar)) |
| `VECTORCRAFT_PRESENT_MODE` | Same as `--present-mode`, which overrides it: `fifo`, `autovsync` or `novsync`; any other value stops the app (see [Desktop graphics processor](#desktop-graphics-processor)) |
| `VECTORCRAFT_FRAME_LATENCY` | Same as `--frame-latency`, which overrides it: `1` to `3` frames; any other value stops the app (see [Desktop graphics processor](#desktop-graphics-processor)) |
| `VECTORCRAFT_NO_PREFS` | No preferences read or written, no default Data Recovery folder and no log file, and no saved PDF presets or loaded ICC profiles kept (agents' test runs; also for `vectorcraft-cli`) |
| `VECTORCRAFT_CONFIG_DIR` | The folder for the preferences and the folders next to them (`PDF Presets`, `Color Profiles`, …), for the app and `vectorcraft-cli run`. Every `mcp` mode uses it for VectorCraft's `Fonts` folder and saved font list. Plain `mcp` also uses it to find the window. |
| `WGPU_POWER_PREF` | Graphics adapter: `low`, `high` or `none` (see [Desktop graphics processor](#desktop-graphics-processor)) |
| `WGPU_ADAPTER_NAME` | Graphics adapter by (part of) its name, any case (see [Desktop graphics processor](#desktop-graphics-processor)) |
| `WGPU_BACKEND` | Graphics backends: `vulkan`, `dx12`, `metal`, `gl` |
| `VECTORCRAFT_GPU_SKIP` | Set by the app when it starts again without a graphics adapter that failed (see [Desktop graphics processor](#desktop-graphics-processor)) |
| `VECTORCRAFT_GPU_SOFTWARE` | Set by the app, with `LIBGL_ALWAYS_SOFTWARE=1`, when it starts again on Mesa's software renderer because no graphics adapter could show the window (Linux and the BSDs), or alone when it starts again with the OpenGL renderer because Metal listed none (macOS; see [Desktop graphics processor](#desktop-graphics-processor)) |
| `RUST_LOG` | Log levels for standard error and the log file (see [Logs](#logs)) |

## macOS: the menu bar

On macOS the menus live in the system menu bar, not in the window's app bar (which keeps the brand mark, Home, the search field and the workspace switcher next to the traffic lights, centred on the bar by `apps/vectorcraft/src/mac_window.rs`). `--in-window-menus` or `VECTORCRAFT_IN_WINDOW_MENUS=1` keeps them in the window, as on Windows, Linux and the web; so does a menu bar AppKit refuses to build (logged). `ui.inspect` says which with `nativeMenuBar`.

- **One menu model.** `crates/ui-egui/src/menus/native.rs` (platform-free, tested on every platform) builds the menu bar from the in-window menus (`menus::menu_tree`, each item through `menus::entry`, which the in-window menus draw too) and lays it out the Mac way: the VectorCraft menu holds About, Settings ▸ (one item per Preferences page, General… ⌘K), Language ▸, Appearance ▸ (UI brightness), Services, Hide VectorCraft ⌃⌘H (⌘H stays View › Hide Edges), Hide Others ⌥⌘H, Show All and Quit ⌘Q (the app's own `app.quit`, so unsaved documents are asked about); those leave Edit and Help. The in-window bar itself never shows the VectorCraft menu (it starts at File, as in Illustrator, on every platform): Language and Appearance have no in-window menu and are synthesized in `mac_layout`, and Quit is File › Exit in the window, relabelled to Quit in the App menu. Window starts with Minimize ⌃⌘M and Zoom and ends with Bring All to Front, and Help is the system's Help menu (its search field). A system key a command (or a user's shortcut) already has stays the command's, and the log says so.
- **The native side** is craft-menu's `crates/menu/src/mac.rs` in craft-libs: muda (`=0.21.1`, default features off, macOS only, no `unsafe`) builds the `NSMenu`s. Labels, enabled and checked are updated in place when anything they show may have changed (a command ran, the document, its history or selection changed, a click or a key press); a change of structure (a recent file, the language, a shortcut) rebuilds the menus. While an interaction is open (for example a move, scale or shape drag, a dialog's preview or the font menu's preview), the app updates them for the document's changes only when the interaction begins and when it ends.
- **Keys stay with egui.** AppKit runs a menu's key equivalents before the window sees the key, so the item's key goes back to egui as the key press it was (⌘X/⌘C/⌘V as egui's Cut/Copy/Paste events), through `raw_input_hook`: `shortcuts::handle` runs it once, user shortcuts apply, and a focused text field keeps ⌘A, ⌘C, ⌘V and ⌘Z. A click runs the item like an in-window click. Bare keys and ⌥/⇧ chords are never key equivalents (they type).
- Built and clippy-checked for `aarch64-apple-darwin` and `x86_64-apple-darwin` from any host: `cargo clippy -p vectorcraft --target aarch64-apple-darwin --all-targets -- -D warnings`.

## Files opened while the app runs (Windows and Linux)

A file opened from the file manager (double-click, Open With, a drop on the executable) or given on the command line while VectorCraft already runs opens as a new document tab in that window, which comes to the front; the second launch exits (#4892). `apps/vectorcraft/src/single_instance.rs`: the running app listens on a loopback port and records the port and two random tokens in `instance.json` next to the preferences (owner-only on Unix). A launch with files reads it, connects, checks the app's greeting, sends the token and the absolute paths as one JSON line and waits for the acknowledgement; the app keeps only existing files (at most 256, 64 KiB per message). A stale file (no listener, a wrong greeting) is ignored and replaced; the app removes its file when its window closes. Launches with `--control` or `VECTORCRAFT_NO_PREFS` neither hand files over nor listen, so tests and agents start as many apps as before; `--new-instance` opens a launch's files in a window of its own. macOS hands Finder's files to the running app as open-document events (`open_documents.rs`).

## Linux: Wayland and X11

On GNOME/Wayland, set **Preferences › User Interface › Title Bar** to **System** and restart to use winit's font-free Adwaita window controls (`wayland-csd-adwaita-notitle`); the app bar is the title bar by default only on a Wayland compositor that leaves the window's frame to the app, such as GNOME's, in a window not opened through XWayland (see the drop and pen items below). On X11, on a Wayland compositor that draws server-side decorations such as KDE Plasma, and in a window opened through XWayland, set **Title Bar** to **VectorCraft** and restart to use the app bar as the title bar instead of the desktop's frame. `VECTORCRAFT_TITLEBAR=app`, `=system` or `=desktop` chooses the frame for one run and takes precedence over Title Bar. The variable is case-sensitive and surrounding spaces are ignored; any other value, such as `unknown`, is ignored and does not override Title Bar.

The window runs natively on Wayland (eframe's `wayland` feature) and on X11. On machines with two GPUs it renders on the one the desktop runs on unless Preferences say otherwise; see [Desktop graphics processor](#desktop-graphics-processor) (#502). The system clipboard (`apps/vectorcraft/src/clipboard.rs`) is craft-libs' `SystemClipboard` (`craft::platform::clipboard`):

- **Clipboard:** under Wayland the clipboard goes through the compositor's data-control protocol (wlroots compositors such as Sway and Hyprland, KDE Plasma), else through its core data-device protocol (`wl_data_device`) on the window's own connection (GNOME's Mutter, the Flatpak on a Wayland session, which has no X11), and under X11 through the CLIPBOARD selection. One Copy offers the text, the SVG (with Include SVG Code on), the PDF (with On Copy: PDF) and the PNG together, with a marker that tells VectorCraft's Copy from another app's. Paste reads the files a file manager copied (`text/uri-list`, else `x-special/gnome-copied-files`, else the Flatpak FileTransfer portal; 1,024 at most), then SVG, PDF, EPS, text and the PNG, and blank text or text that only names a picture gives way to the picture. A clipboard that can't be opened is tried again at most once a second, and logged once when it goes and once when it comes back. egui's own text paste into fields goes through smithay-clipboard and works either way.
- **Clipboard owners that never answer (#510):** reading the clipboard waits on the app that owns it: arboard gives up on an X11 owner after 4 s for each format it tries, and a Wayland read waits for the owner to send its data. So on Linux the check that enables the Paste menu items runs on a background thread with a second clipboard handle (installed as `Services::clipboard_probe`), only while nothing is copied in the app and a document is open, and the window keeps drawing. Every arboard read on Linux and the BSDs on the UI thread (a paste's text, and a Copy or Cut checking what the clipboard held) runs on a worker thread and waits 2 s at most, a bitmap 10 s: an owner that never sends its data costs one read that wait, and later reads fail at once until it answers. A paste's SVG, PDF, PNG, bitmap and file-list reads run on the paste's background thread, so the UI thread does not wait for them. On X11, quitting waits up to 27 s for the Paste menu check's background thread to drop its handle before the app drops its own, so the app's handle is the last one and hands what it copied to the clipboard manager when one runs, and quits after that wait even when the handle has not been dropped. The app takes its windows off screen before these waits (`apps/vectorcraft/src/quit_windows.rs`). An X11 main window, an XWayland one included, is hidden. winit cannot hide a native Wayland window, so on Linux the app attaches no buffer to the main window's surface, which unmaps it while the window and its connection stay open for the Wayland clipboard. On Linux the X11 windows of floating panels and documents are unmapped through a second X11 connection. On native Wayland, floating panels and documents are normally drawn inside the main window; on the BSDs a native Wayland main window stays on screen until the waits end. Windows and macOS keep the check on the UI thread: Windows only asks which formats the clipboard holds, macOS asks the pasteboard server.
- **Copied files:** files copied in a file manager (`text/uri-list`; `CF_HDROP` on Windows, file URLs on macOS) paste as the first one that is art (SVG, PDF, EPS, EMF/WMF or a bitmap; a `.ai` or `.ait` file from the editing data it holds, else as the PDF or PostScript it holds), before the clipboard's other formats (which include the files' paths as text).
- **Dropping files under Wayland (#1357):** the bundled winit fork accepts drop offers containing local file URLs in `text/uri-list` and passes the resulting paths to VectorCraft. The Wayland drop handler covers that format only. If a drop fails, copy the file in the file manager and paste it, or use File › Place or Open. To try XWayland, set **Preferences › User Interface › Linux Display Server** to **X11 (XWayland)** and restart (#1151), or start with `env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET vectorcraft`. The preference (`linuxDisplayServer`, read at startup in `apps/vectorcraft/src/main.rs`) uses XWayland when `DISPLAY` is set and the required X11 libraries are installed. Otherwise VectorCraft opens on Wayland and logs why.
- **Pens and pen displays under Wayland (#491, #2028):** winit 0.30 doesn't bind the Wayland tablet protocol (`zwp_tablet_v2`; tablet input arrives in winit 0.31, [winit#4318](https://github.com/rust-windowing/winit/pull/4318), [egui#7731](https://github.com/emilk/egui/pull/7731)). Since Plasma 6.3, KWin no longer turns tablet input into pointer input for such apps ([kwin!6336](https://invent.kde.org/plasma/kwin/-/merge_requests/6336), commit [25c65abd](https://invent.kde.org/plasma/kwin/-/commit/25c65abddd95eb87fb892a8594faccbf509ff62f)), and GNOME's Mutter does not turn it into pointer input either (that commit's message): on KWin the pen moves the compositor's cursor over the window, but the app gets no motion or presses and shows none of its own cursors. A native Wayland window reads the pen itself when `/proc/bus/input/devices` lists a pen as the app starts and the compositor offers `zwp_tablet_manager_v2`: craft-libs' tablet reader (`craft::tablet`, started by `WaylandPenStart::start` in `apps/vectorcraft/src/tablet.rs` once the runtime is installed) reads the pen's pressure, tilt, barrel rotation, airbrush wheel and eraser end, and its moves and presses, on the window's own connection. Mouse input passes through unchanged, preceded by releases of any active pen buttons at the last pen position; queued pen input waits until held mouse buttons are released and the runtime has consumed mouse events, including deferred motion, so a pen hover cannot move a mouse drag and mouse moves cannot take pen pressure readings. The reader gives the pen's moves and presses to the main window only, so floating panels, document windows and dialogs are drawn inside the main window after the first pen motion or button event over the main window. Until then, the pen cannot reach a native floating panel. The pen does not reach window decorations that the windowing library draws. The reader sets the pen's cursor from the cursor shape of each frame, so at a display scale of 1, where the runtime shows a tool's pointer as a cursor image, the pen shows a crosshair in its place. The tablet reader logs `tablet: Wayland tablet-v2 reader started`, or a `tablet:` warning with the reason it could not start. If startup fails, the compositor may still provide pointer input; the existing window policy stays unchanged. By default the app still runs under XWayland, which supports the tablet protocol and hands the pen to X11 apps as a pointer: Preferences › User Interface › Linux Display Server's Automatic (the default) and X11 (XWayland) When a Pen Is Attached (`x11WithPen`) open the window through XWayland when `/proc/bus/input/devices` lists a pen as the app starts, a device with the `BTN_TOOL_PEN` key and the `ABS_X` and `ABS_Y` axes, and log `pen found (<the pen's name>): opening the window through XWayland`, as PhotoCraft does (#4967; `VECTORCRAFT_NATIVE_WAYLAND=1` keeps the window on Wayland unless Linux Display Server is set to X11). When the window stays on Wayland on such a session, the log says why (#5622): `no pen in /proc/bus/input/devices`, `can't look for a pen` with the reason, `VECTORCRAFT_NATIVE_WAYLAND is set`, `there is no X display (DISPLAY is unset)`, or that the X11 libraries aren't all installed. The Flatpak gets no X display on a Wayland session (`--socket=fallback-x11`); `flatpak override --user --nosocket=fallback-x11 --socket=x11 ai.storyteller.vectorcraft` gives it one and keeps its Wayland socket. `--socket=x11` alone is not enough: while `fallback-x11` is set, Flatpak gives the app no X display whenever Wayland is available. `GDK_BACKEND=x11` does not move the window to XWayland: winit does not read it. Under X11 the log lists the pens the X server lists (`tablet: pens listed: …`, for example `xwayland-tablet stylus:16` under XWayland, or `the X server lists no pen`) and the first event from each pen (`tablet: events arrive from the pen …`). For a pen attached after the app started, either run the app under XWayland (Preferences › User Interface › Linux Display Server › X11 (XWayland); `env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET vectorcraft`; for a desktop launcher, put `env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET` before the command in its `Exec=` line), or turn KWin's deprecated emulation back on for the whole session by setting `KWIN_WAYLAND_EMULATE_TABLET=1` in KWin's environment (for example in a file under `~/.config/environment.d/` or in `/etc/environment`) and logging in again. The pen then works as a mouse. Under XWayland the app also reads the pen's pressure (next item); with KWin's emulation on native Wayland the pen has no pressure. Other compositors that don't emulate a pointer for tablets behave the same way.
- **Pen pressure under X11 and XWayland (#764):** winit 0.30 hands a pen to an X11 window as a mouse, without its pressure. When the window is on X11, XWayland included, the desktop app opens a second X connection (x11rb's `RustConnection`) and reads XInput2 raw events for every device (`apps/vectorcraft/src/tablet.rs`, from PhotoCraft's `crates/tablet`). A device with an `Abs Pressure` valuator is a pen, unless its XInput type is `TOUCHPAD` or `TOUCHSCREEN`. While a pen is the pointer that moved last, its pressure, scaled from the valuator's range to 0..1, reaches the tools that use pressure: the Paintbrush's pressure-sensitive brushes and the Liquify tools' Use Pressure Pen. The reader also reads `Abs Tilt X` and `Abs Tilt Y` (from a pen that has both) in degrees, scaled to ±60° when the valuator's range does not fit in ±90, and `Abs Rotary Z` (an Art Pen's barrel rotation) as a turn with the middle of the range at 0°; the Paintbrush records them for brushes with Tilt, Bearing and Rotation variation. A pen device whose name or XInput type contains `eraser` (in any case) is the pen's eraser end: while the pointer is over the window, the canvas selects the Eraser tool when the eraser end moves, and it selects the tool used before when the tip moves again (`crates/ui-egui/src/stylus.rs`). The X server needs XInput 2.1 or later; otherwise the log has a `tablet pressure:` warning with the reason, and the pen draws at full pressure.
- **Pen tilt and rotation on macOS (#764):** with each tablet event's pressure (#852), `apps/vectorcraft/src/mac_tablet.rs` reads its `tilt`, −1..1 on each axis, scaled to ±60° with each axis keeping AppKit's sign (x positive to the right, y positive towards the bottom and the user), and its `rotation`, negated to run clockwise. Until a pen reports a tilt or a rotation other than 0 after it comes near the tablet, that value reads as none, since a pen without one reports 0. The Paintbrush records them as it does under X11.

## Fonts: craft-fonts (optional build input)

Font files are never committed to this repository. Fonts shared by the Crafting Apps live in
[storytold/craft-fonts](https://github.com/storytold/craft-fonts). To add
a font, add it there. (The Latin fonts in `assets/fonts/` predate the rule and stay.)

VectorCraft builds, tests and runs without craft-fonts. To embed its Japanese fonts (BIZ UDPGothic
for UI text, Shippori Mincho and BIZ UDMincho for document text), point the `CRAFT_FONTS_DIR` build
option at a checkout:

```sh
git clone https://github.com/storytold/craft-fonts ../craft-fonts
CRAFT_FONTS_DIR="$PWD/../craft-fonts" cargo run --release -p vectorcraft
CRAFT_FONTS_DIR="$PWD/../craft-fonts" cargo xtask ci   # also runs the Japanese-glyph tests
```

- `crates/text/build.rs` reads the checkout's `fonts/manifest.txt` and lists every font in it as
  `vectorcraft_text::CRAFT_FONTS` (empty without `CRAFT_FONTS_DIR`). Give it an absolute path:
  build scripts run in the crate's directory (a relative path is taken from the workspace root
  as a convenience, but CI and the docs always use absolute paths). Nothing is downloaded, and
  craft-fonts is never a `Cargo.toml` dependency. A bad path is a build warning, or an error with
  `CRAFT_FONTS_REQUIRED=1` (release builds).
- Desktop builds compile in only the tab-title face (below) and Source Sans 3 Regular. The program
  reads the other craft-fonts faces and the other `assets/fonts` faces from a `fonts` folder at run
  time. `build.rs` assembles the folder in its `OUT_DIR/font-folder`, and
  `cargo xtask font-folder <dest> <program>...` writes the same folder for a package and fails when
  a program was built for another folder. The build computes an id from the folder's file paths and
  sizes, the SHA-256 hashes in the craft-fonts manifest, and an FNV-1a hash of the bytes of each
  `assets/fonts` file and of each craft-fonts file whose manifest row has no valid SHA-256 hash. It
  compiles the id into the program. The folder holds the same id in `id.txt`, and the program logs a
  warning when the ids differ. The program uses `VECTORCRAFT_FONTS_DIR` when it is
  set. Otherwise it uses the first of `fonts` beside the executable, `../Resources/fonts` (macOS
  app bundle), `../share/vectorcraft/fonts` (Linux and FreeBSD) and the build's own folder that
  holds the listed files, so `cargo run` finds the folder without a copy. `VECTORCRAFT_PACKAGED=1`,
  or a nonempty `VECTORCRAFT_BUILD_SHA` when `VECTORCRAFT_PACKAGED` is unset, makes a packaged build
  and omits the build's own folder from lookup. Any other explicit `VECTORCRAFT_PACKAGED` value,
  including `0`, keeps the build's own folder in lookup. `cargo xtask font-folder --packaged`
  requires a packaged build. On first use, files in the installed folders are memory-mapped, and files
  in the build's own folder or the folder selected by `VECTORCRAFT_FONTS_DIR` are read into memory.
  A missing file, or one whose size differs from the build's, is skipped with a warning in the log,
  and text uses the other fonts. The desktop app shows each warning once in the status bar.
  `vectorcraft-cli` prints these warnings to stderr
  after each command (except `mcp`). The headless MCP server returns each warning once in its next
  tool result, and `text.fontList` returns them in `warnings`.
- `VECTORCRAFT_EMBED_FONTS=1` at build time compiles every face into a desktop build, which then
  has no font folder. The nightly builds use it, and so should `cargo install`, whose program
  otherwise reads the fonts from the checkout's build folder.
- `build.rs` stores the fonts it compiles into the program deflated: `vectorcraft_text::PACKED_FONTS`
  has the craft-fonts faces. `craft_fonts::BUNDLED_FONTS` has the `assets/fonts` faces and is private
  to the crate. Each font's names, metrics, axes and character map stay uncompressed, so listing fonts
  and finding the one that has a character unpack nothing. The program unpacks a font in memory once
  and keeps it until it quits: for a document, when something first needs the whole file, such as text
  drawn in the font, a preview in a font menu or a file that embeds it; for the interface, at the start
  for the faces that lead a font family and those of the interface language, and otherwise when the
  interface first needs one of the font's characters. In `CRAFT_FONTS` the `bytes` of these faces are
  empty; `craft_fonts::with_bytes` unpacks them. The language-name face is stored as it is, and so
  are the files of the font folder.
- The tests that CI's groups and shards run are built with `VECTORCRAFT_EMBED_FONTS=1`. The
  `font-folder-tests` step of `cargo xtask ci` runs without `VECTORCRAFT_EMBED_FONTS`, in CI's
  `font-tests` job. The text library tests read the build's font folder, and the CLI test checks
  that a missing folder is reported in JSON and on stderr.
- Of the craft-fonts faces, web (wasm32) builds embed only BIZ UDPGothic Regular (4.7 MB for the
  uncompressed file) and a few characters of Noto Sans CJK SC for the language names (see
  Localisation below), to stay well under
  static hosts' per-file limits (Cloudflare Pages: 25 MiB). Shippori Mincho, which this repo used to
  embed everywhere, was 8.7 MB, so the web build is still smaller than before.
- Document text: the Japanese faces join the font database after the bundled fonts (Mincho first),
  so they are the fallback for Japanese after the requested font; installed system fonts come after.
  Noto Sans Thai (when the checkout has it) is the fallback for Thai where no Thai font is
  installed, and the web build fetches it before the app starts (`crates/text/web-fonts.txt`).
  Noto Sans Georgian (when the checkout has it) is the same for Georgian.
  All other supplied faces follow those existing document fallbacks in manifest order, so they
  can also be selected by family name. This does not change which faces the web build embeds
  or fetches, and no craft-fonts faces are registered when the optional input is absent.
- UI: `ui_fonts()` (`crates/ui-egui/src/ui_fonts.rs`) hands them to the framework's interface font
  stack, which puts the UI language's faces after the interface face (ahead of it for a script
  that face lacks and that doesn't fit a Latin row, such as Georgian), then the other scripts'
  faces, then the installed fonts it finds for other scripts on the desktop. On the web the
  interface fetches the `startup`, `demand` and `background+interface` faces from their
  `fonts/<sha16>/<file>` URLs. It fetches the UI language's faces at once and the others when
  text needs them.
- Document tab titles: desktop builds also embed the Noto Sans Condensed SemiBold row of the
  checkout's opt-in `fonts/latin-manifest.txt` (`Embed::tab_face` in `crates/text/build.rs`).
  By default, document tab titles use this face, scaled to the x-height of the
  semibold face. The document font list omits the condensed face. Without `CRAFT_FONTS_DIR`, on the web, or
  with a checkout that lacks the row (a build warning), these titles use the semibold face.
  Preferences › User Interface › Document Tabs › Regular-Width Tab Titles (`regularWidthTabTitles`, off by default)
  draws document tab titles in the semibold face instead. Builds without the condensed face hide the row.
  `prefs.set` still stores the value without changing tab titles.
- Tests that need Japanese or Georgian glyphs skip with a message when built without craft-fonts. The FreeBSD
  CI job and every release job (`release.yml`) check craft-fonts out at a pinned commit; release
  packages carry each embedded font's `OFL-<family>.txt`.

### Leaving out the bundled fonts (embedders)

The Latin fonts in `assets/fonts/` are loaded by `vectorcraft-text`'s `bundled-fonts` feature. Web
builds compile them in (3.4 MB of the binary); desktop builds compile in Source Sans 3 Regular and
read the others from the font folder. The feature is on by default, and `vectorcraft-engine`'s default
`bundled-fonts` feature turns it on, so the apps and anything built on the engine with its default
features have them. An
embedder that brings every font itself at run time (`FontDb::add_font`, say a web app serving its
own font catalogue) depends on the engine with `default-features = false` and doesn't ship them
twice. Its font database starts without them: on the web and without craft-fonts it starts empty,
and text has no glyphs until a font is added.

An embedder that also hosts the egui panels depends on `vectorcraft-ui-egui` with
`default-features = false` as well: its own `bundled-fonts` feature, on by default, turns the
engine's on; `vectorcraft-mcp` has the same feature. The panels' interface faces come from the
framework, with or without these features: Inter Regular and SemiBold (cut to Latin, Greek and
Cyrillic) and egui's Hack for monospace, which craft-fonts' monospace face leads when the build
embeds it. With `bundled-fonts`, the panels also draw characters that the cut leaves out, such as
▲ and ▼, in the bundled Inter Regular. `vectorcraft-ui-egui`'s `interface-fonts` feature is still
declared but changes nothing.

The panels and dialogs draw in egui's proportional and monospace families and the framework's
semibold family (`craft::ui::fonts::SEMIBOLD`), and egui panics drawing text in a family no font is
bound to. `embed::install(ctx, spec, &vectorcraft_ui_egui::ui_fonts())` binds them; the desktop and
web apps call it once when they create the app (the web app adds `.fetcher(BrowserFetcher)` so the
served faces are fetched), and an embedder that draws the panels or dialogs calls it once on its
context. It replaces the context's font definitions, so an embedder's own faces go into the stack
(`ui_fonts().app_face(…)`) before it is installed.

- The workspace declares `vectorcraft-text` and `vectorcraft-engine` without default features, so
  each crate that wants the fonts asks for them (the apps, and `vectorcraft-testkit` and
  `vectorcraft-testkit-core` for tests); a crate whose tests lay type out asks for `bundled-fonts`
  in its dev-dependencies (or gets it through one of the two testkits).
- `cargo xtask ci`'s `no-bundled-fonts` step also checks that `vectorcraft-ui-egui` and
  `vectorcraft-mcp` without their default features turn them on nowhere, for any target
  (`cargo tree -p vectorcraft-ui-egui --no-default-features --target all -e features,normal -i
  vectorcraft-text`, and the same for `vectorcraft-mcp`), and with them do; a test of either can't
  see that configuration, since their dev-dependencies turn the fonts on.
- `cargo test -p vectorcraft-text --no-default-features --test without_bundled_fonts` checks the
  configuration without them. `cargo xtask ci` runs it in its `no-bundled-fonts-tests` step, and its
  `no-bundled-fonts` step also lints `vectorcraft-ui-egui` without its default features. A test of
  `vectorcraft-ui-egui` (`--test install_fonts` included) can't check it, since its dev-dependency
  `vectorcraft-testkit` turns the fonts back on. In CI the `font-tests` job runs the test and the
  `font-folder-tests` step (`cargo xtask ci font-tests`) beside the gate. It skips both on a pull
  request that selects no tests, or that selects only some and touches no fonts code. CI's
  `lint` job runs the `no-bundled-fonts` step (`cargo xtask ci checks`).

### Arabic fonts and the web build

Desktop builds load craft-fonts' Arabic families into the document font database (Noto Sans
Arabic first, the fallback for Arabic text; the others are picked by name).

The web build doesn't embed them (wasm size). Instead `crates/text/web-fonts.txt` lists the faces
it fetches from beside the wasm. `startup` faces load before the app starts, `background` faces
load afterward for documents, and `demand` faces load when the interface or a document needs them.
`background+interface` faces such as NanumGothic load in the background for document fallback
and can also be requested by the interface. Type in a document needs a `demand` face when it names
the face as its font, or when its own font lacks a character of one of the face's scripts and no
other loaded font draws and shapes it, alone or with its marks. A loaded font that layout prefers to
the face is kept although it does not shape the script. Until the face arrives, the type is drawn in
the loaded fonts.

- `crates/text/build.rs` turns the list into `vectorcraft_text::WEB_FONTS` (URL
  `fonts/<sha16>/<file>` and the SRI hash, from the craft-fonts manifest) and `SERVED_FONTS` (the
  `startup`, `demand` and `background+interface` faces, with the same URLs).
- `cargo xtask web-fonts` (`xtask/src/web_fonts.rs`), the Trunk `post_build` hook, copies each file
  there once with its license, checking the font's SHA-256. A listed face the checkout lacks is
  skipped with a warning, as in `build.rs`, so an older craft-fonts just means fewer fonts.
- `crates/text/src/fontdb/demand.rs` collects the `demand` faces of `SERVED_FONTS` that documents need
  while their type is laid out (`FontDb::take_demand_faces`).
- `apps/vectorcraft-web/src/fonts.rs` fetches and registers them. Documents get the `startup`,
  `background` and `background+interface` faces of `WEB_FONTS` and the `demand` faces that
  `FontDb::take_demand_faces` lists, and the interface gets the faces of `SERVED_FONTS`. A `demand`
  face that both need at the same time is fetched once. The app logs `web font …` for any document font
  that fails. A request that gets no bytes for 30 seconds is ended
  (`font_download.rs`). When it brought at least 64 KiB, the app asks at once for the rest of the file
  with a `Range` request; a server without byte ranges sends the whole file again. Otherwise the fetch
  fails. The interface font stack fetches its faces again later, as the app does with the `demand` faces
  of documents, and both continue from the bytes that arrived. The document font database does without a
  `startup`, `background` or `background+interface` face until the page loads again. The app checks each
  complete file against its SHA-256. It adds a fetched face beside a loaded font of the same family, style
  and version when that font lacks some of its characters (`FontDb::add_served_font`).

Try it: `cd apps/vectorcraft-web && CRAFT_FONTS_DIR=$PWD/../../../craft-fonts trunk serve`. To serve
another craft-fonts face on the web, add a line to `web-fonts.txt`.

## Localisation

Hindi (`hi`, हिन्दी): complete machine-assisted catalog; every `hi-*` locale resolves here, with
0 and 1 singular and 2+ plural. Desktop text uses an installed Devanagari font or an embedded
craft-fonts face tagged `Deva`. The web needs that font supplied separately. Native wording
review is pending; see [Hindi terminology and checks](localization-hi.md).

Strings in code stay English and are the default lookup keys. `crates/ui-egui/src/i18n` maps them to display
text at render time from one catalog per language (`i18n/<code>.tsv`; the format is documented in the header of
`zh-hant.tsv`). Command ids, menu paths used for logic, `ui.menu.list`, the control channel, the CLI and MCP
always use the English ids and labels, so agents and scripts never see translated text.

Languages shipped: English (`en`, the source), Traditional Chinese (`zh-hant`, complete, in the vocabulary used
in Taiwan; `zh-TW`, `zh-HK`, `zh-MO` and `zh-Hant-*` locales all resolve to it), Simplified Chinese (`zh-hans`,
complete, in the vocabulary used in mainland China; `zh-CN`, `zh-SG`, `zh-Hans-*` and a bare `zh` resolve to it,
so the two scripts never mix), Japanese (`ja`, complete), Korean (`ko`, complete; every `ko-*` locale resolves to it; a count takes no plural, and Hangul is drawn with an installed system font), Vietnamese (`vi`, complete; every `vi-*` locale resolves to it; a count takes no plural, so plurals have one form), Finnish (`fi`, complete; every `fi-*` locale resolves to it; one/other plurals with the partitive after numbers other than 1), German (`de`, complete; `de-DE`, `de-AT`, `de-CH` and every
other `de-*` locale resolve to it), Spanish (`es`, complete, in neutral
international Spanish; every `es-*` locale such as `es-ES`, `es-MX`, `es-AR` or `es-419` resolves to it), French (`fr`,
complete; `fr-FR`, `fr-BE`, `fr-CA`, `fr-CH` and every other `fr-*` locale resolve to it), Italian (`it`,
complete; `it-IT`, `it-CH` and every other `it-*` locale resolve to it), Russian (`ru`, complete; every `ru-*`
locale such as `ru-RU`, `ru-BY` or `ru-KZ` resolves to it), Ukrainian (`uk`, complete; `uk-UA`,
`uk_UA.UTF-8` and every other `uk-*` locale resolves to it; integer plurals use one/few/many), Hungarian (`hu`, complete;
`hu-HU` and every other `hu-*` locale resolves to it; a count takes the singular, so plurals have one form), Polish (`pl`, complete; `pl-PL` and every other `pl-*`
locale resolve to it; plurals use one/few/many, with 21, 31 … taking many), Swedish (`sv`, complete; `sv-SE`, `sv-FI` and every
other `sv-*` locale resolve to it), Georgian (`ka`, complete; `ka-GE` and `ka_GE.UTF-8` resolve to it; one count-neutral plural form), Catalan (`ca`, complete; `ca-ES`, `ca-AD`, `ca-FR`, `ca-IT` and every other `ca-*` locale resolve to it; one/other plurals), Czech (`cs`, every menu label) and Brazilian Portuguese
(`pt-br`, complete; `pt-BR`, `pt_BR.UTF-8` and other tags that resolve to `pt-br` through `candidates`). Untranslated text falls back to English until its rows are added.

- `tl!("…")` translates a literal into the language the UI is drawn in; `i18n::t(s)` is the same for a
  `&str`. `tr(lang, s)` takes the language; `tr_ctx` when one English word needs different translations;
  `tr_id(lang, command_id, label)` for menu items (keyed by command id, English label as the fallback);
  `tn` / `trn(lang, n, one, other)` for plurals; `fmt` fills `{name}` placeholders, which a translation may
  reorder.
- The shared widgets (`widgets::check`, `dropdown`, `menu_item`, the buttons, `label_row`, tooltips of
  `icon_button`…), the menus, the dock, the toolbar, the dialog frame and `panels::empty_state` translate
  the text they are given, so a panel mostly needs its literals wrapped in `tl!` to be covered by the tests.
- The language is Edit › Preferences › User Interface › Language or, on macOS, VectorCraft › Language (the
  `app.language` UI command, `{lang: auto|<code>}`); both set the `interfaceLanguage` preference (`auto` or a language
  code; `auto` follows the system locale: `VECTORCRAFT_LOCALE`, then `LC_ALL`/`LC_MESSAGES`/`LANG`/`LANGUAGE`,
  the macOS preferred languages, the Windows user locale; on the web, `?lang=<code>` in the address, then
  the browser's `navigator.languages`). The Preferences dialog previews the chosen language before OK.
- To add a language: add `<code>.tsv` and one row in `i18n::LANGUAGES` (code, native name, catalog, plural
  rule). The Language menu, the dropdown, locale matching and the catalog tests (well-formed, no duplicates,
  placeholders and ellipses agree, command ids exist, every row of a partial catalog is a string the UI
  shows, the UI fonts have every glyph, no Simplified characters in `zh-hant`) pick it up. Set `complete_menus`
  once the menus and `tl!` literals are translated; the untranslated report then lists what the catalog lacks
  (`VECTORCRAFT_I18N_DUMP=strings.txt cargo test -p vectorcraft-ui-egui dump_source_strings -- --ignored` lists every
  English string).
- A missing translation shows the English text until a translator adds the row, and fails no build. A few tests
  do fail on a missing row: every catalog with `complete_menus` needs the `UI_STRINGS` rows
  (`strings_the_ui_shows_are_in_every_complete_catalog`), the PDF page box names
  (`every_complete_catalog_names_the_page_boxes`) and the save panel's file types
  (`save_panel_file_types_are_in_complete_catalogs`), and every language in `COMPLETE_MESSAGES` needs the
  cutting-banner and recovery messages (`banner_and_recovery_messages_are_translated_in_every_complete_catalog`)
  and the script warning question (`script_warning_off_question_is_translated`). `cargo xtask i18n-report` prints, per language, the strings its catalog lacks (menu strings,
  `tl!` and `tl_later!` literals and literals given to `tr`, plural forms given to `trn`, undo step names, menu labels,
  render-site labels, status and error messages, the parts of a message that have rows of their own (such as `variable-kind`
  and `liquify-tool`), font messages, PostScript error meanings, default swatch names,
  the PDF page box names, which need rows with the context `page-box`, run-time choice names), and `cargo xtask ci` prints the same list in its `i18n-report` step.
  The report is the test `i18n::tests::untranslated_report`, run with `--nocapture`; it fails only when a
  scan finds too few strings to be working. The glossary terms in `TERMS` are checked word for word;
  any other test that needs a translation compares with the catalog lookup (`tr(lang, "English")`) where it can.
- `cargo xtask catalog-rows`, a step of `cargo xtask ci`, finds the missing rows of the tests above from the text of the
  sources and the catalogs, without building the interface. It also reads the words and menu paths written in
  `palette.rs` that the Command Palette's tests need in every catalog. It lists each string with the catalogs that have
  no row for it, for example after the English text of a row is respelled or a language is added. A feature that adds
  English text only does not fail it: the step reads the lists that `LISTS` in `xtask/src/test_lint/catalog_rows.rs`
  names, and a new test that needs a row in every catalog gets an entry there. The strings of these lists have to be
  written out as literals. The step does not see strings that a test collects while it runs, such as the menus of
  palette results that share a name, or a banner message that is not the argument of a `bad` call.
  The step also reads the messages that a test expects of a crate, as in `message_literals_in(&["color"])` or
  `warning_literals_in(&[krate])` with a list of crates and texts, and fails when no string in the code of that crate
  that ships gives one of them. Those tests read the strings of the sources, so a message has to be written in one
  string or one `concat!`. The name of a `const` or a `static` can stand in its braces. A local there is a value: a sentence whose
  end comes from `{now}` is another message. The step reads the texts that an `assert!` looks for, and a name there
  stands for what binds it at that place. It does not look up a text that the list takes from a constant of another
  crate, one in a condition that can hold without it (`!`, `||` or a comparison), or one that comes through a
  `let mut`.
- `cargo xtask icons`, a step of `cargo xtask ci`, reads the sources and fails when a button has no icon: a command that
  a custom toolbar can hold, a panel, an effect, or a button of the Control bar, the bars at the selection and the
  Properties panel. It also fails on an icon name that nothing draws, an icon that two commands share, and a command
  with more than one row in `ICONS`. Every drawing in `COMMAND_DRAWINGS` needs a row in `ICONS` or `SLOT_ICONS`.
  A row of `SLOT_ICONS` gives its icon only up to its last number. Write that as a decimal number, or as a constant whose
  own value is one. When a list that the step reads moves, the error names the file and the path to correct.
  For a new command, draw `assets/icons/dc-<name>.svg`, list it in `ASSETS.md`, and add it to `COMMAND_DRAWINGS` and
  `ICONS` in `crates/ui-egui/src/custom_toolbars/icons.rs`. Drawings for other buttons belong in `icon_data.rs`.
  The step also renders every drawing in `assets/icons` at 10 pixels per unit. It fails when a drawing other than
  `dc-blank` has no ink, when the ink goes past the box of 24 units, or when the longer side of the ink is under
  20 units. Line widths count. It also fails on a filter, which it does not measure, and on a shape that reaches more
  than 12 units past the box, even when it is clipped. A symbol that is small by design, such as a chevron, is an
  entry of `SMALL` in `xtask/src/test_lint/icons/ink.rs` with its reason.
  A command whose button shows text by design, such as a size, is an entry of
  `crates/ui-egui/src/custom_toolbars/text_buttons.txt` with its reason, and an
  option button that shows a word is an entry of `WORD_BUTTONS` in `xtask/src/test_lint/icons.rs`. The source scan can
  miss menu rows with computed command IDs and effects with IDs it cannot read. The test
  `a_button_without_an_icon_is_listed_as_text` in `crates/ui-egui` checks palette results, including every built-in
  effect in the Effect menu, and menu buttons.
- `cargo xtask script-tests`, a step of `cargo xtask ci`, runs the tests of the Python scripts in `.github/scripts`
  with Python 3.10 or newer. `cargo xtask ci` leaves the step out on a computer without it. One of the tests fails on
  a regular expression in which an anchor belongs to one alternative only, as in `^a|b`: the daily analysis of `main`
  counts that as a fault, and the nightly build is not signed while it finds one. Write `^(?:a|b)`, or search for each
  alternative by itself. The test reads every string literal in the scripts, so it does not check an expression
  assembled from several strings at runtime as a whole.
- Translations are clean-room: written from the meaning of the English text in ordinary vocabulary, never
  from another product's localisation resources. Product and technology names stay in Latin letters.
- Status-bar messages and errors stay English where they are made (`app.ui.status`, `EngineError`: the
  control channel, MCP and tests read them) and are translated only where the status bar draws them
  (`i18n::msg`). `@msg` catalog rows hold a whole message or a template such as
  `Couldn't open {name}: {e}`; `{_1}`, `{_2}` … stand for the format string's `{}`, and the values in the
  placeholders are translated in turn (the reason after `: {e}` is often a message too). The names of
  the features a paste dropped are UI labels written `tl_later!("…")`, which keeps them in English in the status
  message and its notes; the paste message and the notes' hover list show them by their plain rows,
  or by an exact `@msg` row when the catalog has one (`i18n::note`). A feature the app does not know is the
  message `Unknown feature: {name}`, whose name is not translated. A template needs text
  between any two placeholders, since the catalog cannot tell where `{a}{b}` splits: make the message with the
  side-by-side values joined into one (`unknown parameter `{key}``, where `key` is `marks.ofset`), and write one
  whole message for each case where a value would be a piece of the sentence (`and others`, `and {n} more`). Name the
  count after a list of names `{n}` and translate the message with a `@msgplural` row: its `{n}` takes only a number,
  while a `@msg` row can split `Arts and Crafts and 2 more` at the first `and`. After a list of numbers, such as ids,
  the count can have another name, and `{n}` is the number the plural follows. The catalog
  leaves out a row whose template has two placeholders in a row or no text; `i18n::tests` fails on such a row
  and on such a message, and the untranslated report counts it as missing. A value that starts with
  `{` is translated only when it has an exact row, so a JSON object stays as it is; a value that starts with `[` is
  also matched against a template that starts with `[` and an index of digits, such as an effect's refusal
  ``[{j}] `{_1}`: {why}``, so its reason is translated while a JSON array stays as it is. A literal brace in a
  row is written `{{` or `}}`, in the English and in the translation: a message made with `format!` keeps the
  doubled braces of its format string, and a plain string literal has each of its braces doubled, so the row for
  `"expected {\"objects\": [...]}"` is `expected {{"objects": [...]}}`. Czech, German, Greek, Spanish, French, Georgian, Hindi, Hungarian, Italian, Japanese, Korean, Polish, Brazilian Portuguese, Russian, Simplified Chinese, Traditional Chinese, Swedish, Ukrainian, Vietnamese, Finnish, Turkish, Catalan, Dutch, Danish, Indonesian, Bulgarian and Gujarati
  translate status and error messages (`COMPLETE_MESSAGES` in `i18n::tests`); the untranslated report lists the
  message literals the scan finds, and the phrases a parameter schema's error builds at run time
  (`SCHEMA_PHRASES`), that one of them has no row for. The scan covers the crates in `MESSAGE_CRATES`, the
  effects and the crates whose errors the engine passes on included. It reads `Err("…")`, `Other(…)`,
  `#[error(…)]` and `status(…)` or `status_first(…)` messages, the texts of `io::Error::other(…)`, the tools' `Action::Status(…)` messages, messages given to an error enum's variant (`PsError::Limit(…)`, the reason
  in `EngineError::Disabled(id, …)`), to the engine's `bad(cmd, …)`, `err(…)` or `error(…)`, and to the PDF writer's
  `bad(…)` or `failed(…)`, and the messages a `.map_err(|e| …)` closure returns (from each `if` branch,
  `match` arm and statement of a block) or the handler a `.map_err(name)` names returns (a closure bound with `let name = |e| …;` or a
  function `fn name(…)`), and skips calls inside comments. A second scan (`i18n/tests/warnings.rs`) reads the warnings
  that files and commands report: what is added to a list named `…warnings` or `…notes`, given to `warn(…)`,
  `note(…)` or a function's `warning`, `note` or `notice` parameter, set in a `note` field, or returned by a function
  whose name ends in `warning`, `warnings`, `note` or `notes`. It also reads the text that a function returns for an
  error (`Err(too_large(n))`). The same scan reads the statuses that `apps/vectorcraft` and `apps/vectorcraft-web` set,
  the notices that the browser app shows on its page, and the errors of the desktop app's clipboard, file and print services. The kinds of art that messages about `.ai` and EPS files list
  (`UNREAD_KINDS`) need rows with the context `unread-kind`, and the report lists the missing ones. Two sentences written
  separately in the source are listed separately. A `@msgplural` row that contains both covers them
  (`VECTORCRAFT_I18N_DUMP_MESSAGES=messages.txt cargo test -p vectorcraft-ui-egui dump_source_strings -- --ignored` lists them
  all). A missing row shows the English message. Other languages show messages in English until they add `@msg`
  rows.
- Not translated on purpose: names that are user data (layers, swatches, fonts, documents), the tab
  title's colour mode, command ids and parameter names inside messages. Not done yet: locale-aware number
  and date formats, right-to-left layout. Japanese UI text is drawn with craft-fonts' BIZ UDPGothic and
  Chinese UI text with its Noto Sans CJK SC when the build has them (see Fonts above), else with an installed
  system font; the glyph test checks Latin and Cyrillic catalogs always and the CJK ones only with craft-fonts.
  The web build compiles in BIZ UDPGothic Regular and fetches Noto Sans CJK SC (16.4 MB) for either Chinese
  interface, or when interface text such as a layer name has a Han character that BIZ UDPGothic lacks.
  Traditional Chinese then shows the mainland forms of its characters. The web does not offer Chinese without that face.
  The web build also fetches the face when type in a document needs it (see
  [Arabic fonts and the web build](#arabic-fonts-and-the-web-build)).
  The language names in Preferences › User Interface and the Language menu do not fetch it, nor the 2 MB Korean face:
  `crates/text/build.rs` cuts the characters of 简体中文 and 한국어 that BIZ UDPGothic lacks from Noto Sans CJK SC into a
  face of a few kilobytes (`crates/text/build/language_names.rs`), and the web build compiles that face in. A language
  whose name needs another large face takes its characters into `CHARS` there.

## Cursors

`crates/tools/src/cursors.toml` lists every `Cursor` value: when it shows, in plain behaviour terms, and where its hotspot is, so whoever draws the cursors knows what each one is for without reading the tools (see Adding a cursor below). `cargo xtask cursors` (part of `cargo xtask ci`) warns about a `Cursor` value with no entry, an entry with no `Cursor` value, a repeated id or a missing field; it never fails the build. `cursors::tool_cursor` maps every value to its drawing, and a value without one does not compile.

### Adding a cursor

The app decides which cursors exist; whoever draws them works from the list. For a new tool state with a cursor of its own: add the `Cursor` variant (`crates/tools/src/cursor.rs`, with a doc comment), return it from the tool's `cursor()` with a tool test, map it in `cursors::tool_cursor` (`crates/ui-egui/src/cursors.rs`), using an SVG in `assets/cursors/` (with its `ASSETS.md` row and `CURSOR_ICONS` entry) whose point is the hotspot (`drawn`: a 48-unit box, one unit per point, the white edge and the black shape as the file has them), or `beside(Crosshair, ...)` with an SVG of the mark alone for a tool that aims at an exact spot, and add its `[[cursor]]` entry to `crates/tools/src/cursors.toml` (when it shows, in plain behaviour terms, and its hotspot). A missing entry only warns (`cargo xtask cursors`): the cursor still works.

## Vendor names gate

`cargo xtask brands` (part of `cargo xtask ci`) fails when user-visible text names another vendor's products or company: string literals in Rust sources (command labels and params docs, menus, panels, MCP tool definitions), `Cargo.toml` descriptions and packaging files. Comments, test files and `#[cfg(test)]` modules are not checked. Say "the reference app" or name the feature itself. A line that must keep an old name, such as an alias that files or preferences from earlier versions still use, or a name another project defines, such as a shared MIME type, carries a `brand-ok` comment. In the Linux desktop entry, whose comments take whole lines, the comment goes on the `#` line just above it; `MARK_ABOVE` in `xtask/src/brands.rs` lists the files that accept a mark there.

## Test lint

`cargo xtask test-lint` (part of `cargo xtask ci`) checks tests that a wrong result can pass, in the lines and tests changed since a base. It fails on a hit of any of its rules: an `assert_eq!` or `assert_ne!` of an expression with itself, such as `assert_eq!(x, x)` (`self-compare`), `#[ignore]` without a reason (`ignore-without-reason`), `thread::sleep` in test code (`sleep`), an assertion in test code that compares a clock reading such as `start.elapsed()` or `Instant::now()`, or that passes when a `recv_timeout`, `wait_timeout` or `timeout` wait runs out (`wall-clock`), test code that reads Rust source outside the audits listed in `SOURCE_AUDITS` (`reads-source`), a test that a `cfg` on it or on a `mod` above it excludes from every CI target that builds the crate (`never-run`), a test whose only checks are that a value exists or a collection is not empty (`is_ok`, `is_some`, `!is_empty`, `len() > 0`: `only-weak`), `assert!(….all(…))`, or `assert!(xs.is_subset(&ys))` and `assert!(ys.is_superset(&xs))`, on a collection (`xs`) the test does not show to be non-empty (`all-unguarded`), a process test that checks only the exit status (`exit-status-only`), a test with no assertion and no asserting helper (`no-assertion`), a silent early `return` on a value from the code under test (`early-return`), an environment variable that no CI leg sets (`env-gate-unset`), a save test that sets `held_from_thread` and rewrites the file without giving it a later modification time (`stamp-race`: on Windows the rewrite can keep the file's stamp and prevent the comparison from starting), the hits of `clock-step`, `shared-folder`, `shared-color`, `shared-state` and `cache-key` ([Tests that fail on one system only](#tests-that-fail-on-one-system-only)), the hits of `document-date`, `export-date` and `link-time` ([Documents compared whole](#documents-compared-whole)), the hits of `deep-stack` and `path-word` ([Tests that depend on the runner](#tests-that-depend-on-the-runner)), the hits of `font-scan` and `render-origin` ([Counts and pixels that vary](#counts-and-pixels-that-vary)), the hits of `value-skip`, `fitted-bounds` and `session-fonts` ([Values that depend on fonts or the processor](#values-that-depend-on-fonts-or-the-processor)), the hits of `default-swatch` ([Swatches a test adds](#swatches-a-test-adds)), the hits of `set-compare` ([Lists compared as sets](#lists-compared-as-sets)), `silent-font-skip` ([Tests that need a font](#tests-that-need-a-font)) and `dialog-before-panel` ([Dialogs in the panel fixture](#dialogs-in-the-panel-fixture)), and the hits of `census`, `mirror`, `constant-echo`, `fixture-only`, `exact-pixel`, `path-text`, `path-format` and `verbatim-path` ([Paths in tests](#paths-in-tests)). `never-run` reports a test only when it can evaluate the `cfg` on every such target; a predicate it does not evaluate, such as a `feature`, counts as unknown, so `#[cfg(all(feature = "gpu", not(feature = "gpu")))]` is not reported. A `never-run` test that still builds on macOS or Windows, such as a test of a macOS-only module, is listed without failing; run it locally on that platform. The base is `--base <rev>` or `TEST_LINT_BASE`; in CI it is the first parent of the checked-out commit, and elsewhere the merge base with `upstream/main` or `origin/main`. Hits on unchanged lines are counted but do not fail it, except a `never-run` test in an unchanged file whose last CI route the change takes away: a changed `mod` declaration or `cfg` in a file that loads it, or a removed `mod` or `#[path]` declaration that was the last one loading it, and a `stamp-race` rewrite on an unchanged line when the change touches the `held_from_thread` assignment, a call that leads to the rewrite, the places that run the closures around such a call (including async polling sites and the closures around those sites), or any line of the function that rewrites the file, such as a deleted `set_modified` call. A function or another whole item that the change moves within a file or to another file counts as unchanged, except for its edited lines and for the hits that it does not have at its old place. A copy counts as new.

`stamp-race` follows the rewritten file through ordered renames. It tracks both locations when a rename can be skipped or its error can be ignored. A check of an unchanged rename result establishes success only for operations that must follow the check. This includes a caller checking the result a closure returns directly. Standard assertions count when their checked operands require the rename to succeed. A checked rename can establish a move through a complete `if`/`else` or a `match` with a wildcard arm when each branch checks that the file moved. Rewrites in match arms also count when the arm expression has no braces. It preserves separate invocations and their operation order across repeated and nested closure calls within a bounded analysis. If invocation expansion, future-transfer tracking or returned-handle tracking exceeds its limit, it reports incomplete analysis instead of accepting timestamp coverage. A setter on the old destination, including through a handle opened before replacement, does not cover the replacement. A handle opened before a path is vacated does not cover a new file written there; in-place rewrites preserve existing handles. Definite handle reassignments use the new opening only when both the assignment and its invocation chain reach the setter; uncertain reassignments cannot establish coverage. Assignments in unused closures or unpolled async blocks do not change handle provenance. A provably empty or access-time-only `FileTimes` argument and a setter on a `FileTimes` builder do not count. A local timestamp value is provably empty only while its initializer and the aliases leading to it have not been reassigned at a reachable execution site before the use. A setter whose file cannot be identified covers rewrites in the same function on build paths that include the setter. It compares path arguments through the tail expressions of plain blocks, without grouping parentheses or a leading `&` and without trailing calls to `as_path`, `as_ref`, `to_path_buf`, `clone` or `to_owned`. It resolves simple local path aliases using the bindings in scope at each use. Separate evaluations of an unknown path call have distinct identities; a local initialized once retains its identity. An empty block tail has an unknown identity and cannot establish timestamp coverage. An unresolved closure parameter has its own identity for each tracked invocation, including calls made through a wrapper. Captures use the identity of the outer binding. A reassigned path has an unknown identity at that use and cannot establish timestamp coverage from its initializer. It leaves out writes, time setters and helper calls in closures given to other code; in a closure the test calls itself, or passes to a recognized execution API, they count. Recognized APIs are qualified standard thread functions or standard thread functions imported into the call site's scope, `spawn` on a scope parameter, `for_each` and `try_for_each` directly after `iter()`, `iter_mut()` or `into_iter()`, and `unwrap_or_else` on an explicit `None` or `Err` constructor, including when the result is assigned or returned. Provably empty array receivers do not run iterator callbacks. Unknown receivers are excluded because a method with the same name may only store the callback. An immediate or bound async closure call counts when its future is awaited or passed to `block_on`, including through simple local future bindings, definite assignments and aliases. Converging future transfers share a search and retain change evidence from each arm. Passing an async closure to a synchronous callback runner does not poll its future. Operations and calls inside async blocks use the same polling rules. Polling sites inside unused closures do not activate those operations or helper calls. Bound callbacks accept a trailing comma and retain both the callee and callback argument as changed-line gates. Statically false guards and short-circuited operands such as the right side of `false && expr` exclude operations, invocations and polls. Short-circuit operators govern their operands within a condition or match guard. The match arm arrow separates the guard from the arm expression. A statically false guard excludes the arm expression while the guard itself can still run. Synchronous closure bodies run after their arguments are evaluated, and rewrites and timestamp setters take effect after their arguments. Enclosing guards, controlling short-circuit operands and conditional attributes on the call or the selected helper count as change evidence for helper invocations. Timestamp coverage excludes mutually exclusive branches of the same invocation, except when a shared loop can execute both across iterations. Assignments to handles, paths, and timestamp values take effect after their right-hand sides finish, including block tails without semicolons. The rule checks handle assignment guards at the original write site. Handle initializers follow the returned value through block tails, unchanged local aliases and standard `File::try_clone` chains. The rule evaluates `cfg(test)` as true and gives equivalent predicates such as `unix` and `target_family = "unix"` the same value. It excludes conflicting values for single-valued target properties and applies known relationships between target operating systems and families, such as Linux requiring `unix`. Feature flags can vary independently. For each comparison claim, it checks conditional code along potential call paths to a rewrite and the thread bindings used there, on build paths that satisfy the file’s inherited module predicates. It resolves thread imports on each build path, including explicit and glob imports from a parent module. Different setters or checked joins can provide coverage on different paths, as long as every build that can run the rewrite gives it a timestamp. Exceeding the configuration limit for a claim reports incomplete analysis. The diagnostic uses evidence from the claim, its potential rewrites and their call paths, and the corresponding conditional code and imports. A parent-thread setter covers a worker rewrite only after a checked join or scope return; checked joins in guaranteed operands of standard assertions also count, including assertions that require `join().is_ok()` or reject `join().is_err()`, while joins in operands that can short-circuit and joins in assertion failure messages do not count. Tail-expression joins retain the execution order of their enclosing closure or block. Operations inside a shared worker retain their local order, including a parent setter after a checked join of a nested rewriting worker. A worker setter covers a parent rewrite only when the rewrite precedes the spawn; joining does not order the setter after parent writes between spawn and join. Between distinct workers, a checked completion of the rewrite before the timestamp worker is spawned establishes coverage; overlapping workers do not. Thread imports that resolve execution APIs and the conditional attributes that cover those imports count as change evidence. When a setter supplies coverage on some builds, the imports that select its runner also count on builds where coverage is missing. A `// test-lint: allow <rule> <reason>` comment exempts its own line and the line below it; `xtask/src/test_lint.rs` lists the rules and their ids. `cargo xtask test-lint --all` lists every hit in the workspace by crate and rule, and does not fail.

### Paths in tests

The tests run on Linux, macOS and Windows. On Windows, paths are written with `\` between names, letter case does not matter, and `std::fs::canonicalize` returns paths that start with `\\?\`. To write a test that passes on every system:

- Compare `Path`s, not their text: `assert!(same_path(Path::new(&found), &dir.join("sub/a.png")))`. Use `vectorcraft_engine::cmd::findfiles::same_path` to compare components. On Windows it ignores letter case and removable `\\?\` prefixes. On Linux and macOS, unequal paths differing only in case return false. Paths requiring a verbatim prefix, such as `report.ai.`, remain distinct from their unprefixed spellings on Windows.
- When the text itself is under test, join one name at a time (`dir.join("sub").join("a.png").to_string_lossy()`). `dir.join("sub/a.png")` keeps the `/` on Windows (`path-text`).
- Build paths with `Path::join`, not `format!("{}/a.png", dir.display())` (`path-format`).
- For a folder's real path, call `vectorcraft_engine::cmd::findfiles::real_path`. It calls `canonicalize` and removes the `\\?\` prefix, which a script's file access refuses (`verbatim-path`). It keeps the prefix when a name cannot be written without it, such as a folder name that ends in a dot.

`cargo xtask test-lint` checks these three rules in tests, and in production code only in the files that `FILE_ACCESS` in `xtask/src/test_lint/os_paths.rs` lists. Code that a `cfg` keeps off Windows is left out.

### Tests that fail on one system only

The pull request gate runs on Linux and gives each test a process of its own. The Windows and FreeBSD runs use `cargo test`, where the unit tests of a crate are threads of one process and run side by side. Five rules find tests that pass in the gate and can fail in those runs:

- `clock-step`: test code adds to a `SystemTime`, or takes from it, a duration that is not a whole number of 100 ns steps. Windows drops the rest, so `clock + Duration::from_nanos(1)` equals `clock` there. Use `Duration::from_nanos(100)` or more. The rule works out the nanoseconds through constants, locals, sums and products. An `Instant` and a plain `Duration` can take any step.
- `shared-folder`: two tests of one file use the same folder under `std::env::temp_dir()`, and one of them, or the function that makes the folder, removes it. A process id in the name does not tell two tests of one process apart. Use `vectorcraft_testkit::TempDir`, or give each test a name of its own.
- `shared-color`: a unit test assigns a document color profile (`edit.assignProfile`), or changes Color Settings, in the process it shares. Other tests then convert colors through that profile, also when the change is made inside `cms::with_active`. Start the test with `if !in_own_process("path::of::the_test") { return; }` (`crate::tests::in_own_process` in the engine and the renderer, `crate::testing::in_own_process` in the app). A test that starts its child process itself has to do so, and return, in the branch that runs without the child's variable or argument: `if std::env::var_os(CHILD).is_none() { … return; }`. The rule also reports a test that makes the change through a function of its file. Put the guard in each test and not in the function: a guard there starts the test it names, and another test that calls the function then checks nothing.
- `shared-state`: a test changes another setting of the whole process with nothing that holds the tests beside it back: the hyphenation exceptions, the trimming of inner stroke lobes, how previews show pure CMYK black (the `blackOnScreen` preference), the font folders, the proof view, the language pack backend, Safe Mode, or, in an integration test, a language other than English. Start the test with `in_own_process`, or hold a guard from its first line (`let _serial = serial();`) that every test reading the setting takes. A guard does not restore the setting: put the earlier value back before the guard goes away, also when the test fails, in the `Drop` of a value declared after the guard. `SETTERS` and `PREFERENCES` in `xtask/src/test_lint/shared_state.rs` list the functions and the preferences. The rule leaves out the only test of a file in the `tests` folder itself, and a call that sets the value in use again. In a unit test of an engine crate or of the interface, a guard is not enough for a change of the fonts or the Language packs, because the documents of the tests beside it get a new revision: the commands of `FONT_COMMANDS` in the same file (such as `text.rescanFonts`), the `fontsFolder` preference, `loadDocumentFonts` as a preference or in an open and the `load_document_fonts` field (each unless set to `false`), `use_document_fonts`, `fonts_changed`, `packs_changed` and `packs::set_backend`, also with the backend in use, need `in_own_process`.
- `cache-key`: two tests of one file call `placed_document::prime` with one literal key. The cache of placed files belongs to the process, so each test can draw the file of the other. Give each test a key of its own. The rule follows the key through the `PlacedDocument`, locals, constants, and the parameters of the file's functions and closures. It does not follow a key from `format!` or an `if`, or compare the keys of two files. It does not report two tests that each keep the guard of one lock, such as `serial()` or `TURN.lock()`, in a local until they use the key. Name a lock of another file by the same path in both tests.

The name in `in_own_process` has to be that of the test the guard is in, with all its modules, or without any for a helper that adds them. A guard that names another test starts that one and returns, so the test checks nothing. The last four rules report such a guard and do not count that test beside another one.

A value the rules cannot work out is not reported, and neither is a change to shared state that a test makes through a helper function, except for `cache-key`. `cargo xtask test-lint` does not find these two cases, so check for them in review:

- A test reads state of the whole process, such as the active color settings, while another test changes it. Read it inside `cms::with_active`, or compare with a value read the same way.
- A test finds a control in one frame and clicks it in a later one, while background work can still move it. Wait for the work to finish, then find the control and click it.

### Documents compared whole

Without a `created` value, `file.new` dates a document with the current time in whole seconds on desktop systems, unless `SOURCE_DATE_EPOCH` sets the time. Two documents are equal only when their dates are. A test that makes two documents and compares them (`assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc)`) fails when a second passes between the two commands. Pass `"created": null` to `file.new` where the test makes them, or the same number for both.

`document-date` reports such a comparison when it finds where the test, or the functions and closures of its file, make both documents without a date. It does not follow a helper of another file, a helper that returns early or one passed as a parameter, and it does not read a comparison inside a closure or an `async` block. It does not report a test when the test, or a function of its file that it calls, mentions `created`, `metadata` or `cfg`, replays a journal (which holds the date), changes a document directly (`doc_mut`), or opens, closes or activates one.

An exported PDF, EPS or AI file holds the time of writing in the same way. Two exports of one document are unequal when a second passes between them: `assert_eq!` on the whole files then fails, and `assert_ne!` passes although the art is the same. `export-date` reports both when it finds the two `document.export`, `document.exportPdf` or `document.exportEps` commands, or the two `vectorcraft_pdf::export` calls with `PdfOptions` that have no `created` or `created: None`, through the locals, functions and closures of the file. Compare the page content or the objects read back, or write both PDF files with `PdfOptions { created: Some(0), .. }`. A PDF with page information marks or Preserve Editing holds the time of writing also with `created`. The rule does not report SVG, PNG and the other formats without a date, two files of different formats, or a test that mentions another `created`, `modified`, `metadata`, `SOURCE_DATE_EPOCH` or `cfg`.

A link keeps its file's modification time only when it reads the file at least 2 s after that time. A test that writes a file, places it in two sessions and compares the two documents fails when those 2 s pass between the two reads. Give the file an old modification time (`File::set_modified`, or a test module's `settle(&path)`) before the test places it.

`link-time` reports a comparison of two sessions' documents (`*a.doc == *b.doc`, or `state(&a) == state(&b)` with a function of the file that copies one and uses more of the copy than its fields and methods) in a test that writes a file and runs `file.place`, itself or through a function of its file, and sets no file time. It does not check which file a time is set on. It does not report two copies of one session's document, such as the ones before and after Undo.

### Lists compared as sets

`assert_eq!(names.iter().collect::<HashSet<_>>(), want.iter().collect())` passes when `names` holds a name twice. Compare a sorted `Vec` on each side. When the expected items are all different, you can keep the sets and assert the number of items as well: `assert_eq!(names.len(), 2)`.

`set-compare` reports an `assert_eq!` in which one operand collects a list into a set and the test writes the other as a collection too (`.collect()`, `.into()`, `BTreeSet::from(…)`). It does not report a list whose length the test also asserts (`got.len() % 2`, `got.len() as u8` and a comparison of the length with itself state no length, and a length does not count when the list changes between the two reads, in an operand of either assertion too, or when its assertion runs only inside an `if got.len() == 2`), items that cannot repeat (map keys, a numbered list, a local that is a set), or a comparison with a set that the code under test returns. When a list repeats items by design, such as the colors of a mesh's vertices, collect it into a local first: `let colors: HashSet<_> = …`.

### Tests that need a font

A test that returns when a font is missing passes without checking anything. `silent-font-skip` reports such a return when neither the block that returns nor the function that looks the font up prints or asserts something. A comment is not a message, because no run shows it.

- For a bundled font (Source Sans 3, Source Serif 4, Inter, JetBrains Mono), `expect` the font.
- For a font of the craft-fonts checkout, use the pattern below. The CI jobs that build with craft-fonts set `CRAFT_FONTS_REQUIRED=1`, so a build that loses its fonts fails.
- For any other font, print `SKIPPED: …` with the name of the font before the return.

```rust
if !db.has_family("Noto Sans Arabic") {
    assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "Noto Sans Arabic is required");
    eprintln!("SKIPPED: needs Noto Sans Arabic");
    return;
}
```

Ask for the font by its name: `db.face_covering('ب')` can find another Arabic font, and the test then runs in a build that lost its own.

The rule reads a lookup on `FontDb::…`, on a local or a parameter declared with `FontDb`, or on a value called `db` or `…_db`. It follows one function of the same file that looks the font up. It does not follow a function of another file.

### Dialogs in the panel fixture

`Panel::new(app, draw)` in the app's tests gives the app a window of its own. A dialog opened on the app before that belongs to the window the app had, so the panel's frames can leave it out. Make the panel first, open the dialog through `&mut panel.app()`, and call `panel.frame()`.

`dialog-before-panel` reports a panel that draws `dialogs` when the last thing the test does with the app before making it is to open a dialog, through an `open` function of a `dialogs` module or through a function of the file whose name starts with `open`. It does not report a test that opens a dialog again through `panel.app()`.

### Sections in the panel fixture

An open collapsible section (`Section::new("Layout", …)`) gives its title to two nodes: the region that holds its rows, and the button in its header. `panel.rect("Layout")`, `focus`, `focused`, `hover` and `press` find the region, so a test that means the header measures or focuses the wrong node. A closed section has only the button. Ask for the header by its role: `rect_role("Layout", Role::BUTTON)`, `click_role`, `focused_role`, or `access_role` with `AccessActionKind::Focus`.

The lint also fails on a hit of `section-name`, which reports these calls when a panel of the same module, or of a module around it, has a section with that title. It reports `click` only when the section is open: a section starts open unless `initially_open`, `open` or `remember` says otherwise, and a click on the title opens a closed one.

### Tests that depend on the runner

The test runner decides the stack of a test's thread, and the machine decides where the temporary folder is. CI compiles the Windows tests on one machine and runs them on another. Three rules find tests whose result depends on this:

- `deep-stack`: a test nests its input 200 levels deep or more (`"[".repeat(300)` with the closing `"]".repeat(300)`, or a helper such as `nested_groups(300)`) on the stack its thread happens to have. Frames are larger on Windows, so the same walk can overflow there. Run it with `vectorcraft_testkit::with_stack(1 << 20, || …)`, or on a `std::thread::Builder` with a `stack_size`. The rule does not report 20,000 levels or more: a walk that recurses once a level overflows every test's stack there. It does not report a test that sets a stack for only some of its walks.
- `path-word`: a test that makes a temporary folder looks for a word that the folder's path can hold. `!status.contains("note")` fails on `Saved <folder>/Untitled-1.png` when the folder's path has `note` in it, and `error.contains("links")` passes on the name of the test's own folder `eps-links`. Compare the whole text, or look for a phrase with a space or punctuation (`"with 1 note"`).
- `build-folder`: test code reads a file under `env!("CARGO_MANIFEST_DIR")`, the folder of the machine that compiled the test. Use `vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR"))`, which takes the folder that Cargo or nextest gives a running test. In a crate without that dependency, write `std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into())`. The rule does not report the macro in an `include_str!`, `include_bytes!` or `include!`, in a build script or in an example.

### Counts and pixels that vary

- `font-scan`: a test counts how often the app builds its menus (`menus.rebuilds`, `menus.tree_builds`) or runs its docked columns (`dock_runs()`). The app scans the installed fonts in the background, and the end of the scan adds a build, also in a process of the test's own. Call `vectorcraft_text::FontDb::global().family_list()` before the app draws its first frame, or before frames without input in front of the first count: it waits until the fonts are read, and menus built earlier are built once more in one of those frames (a frame that moves the pointer can put that off). The rule looks for that call in the test and in the functions of its file that it calls. It also reports a test of the interface that sends the event of a pointer move (`PointerKind::Move`, `PointerMoved`) and then asks for the object under the pointer (`hover_target`, `hover_object`) without a wait before the move. A move that the test only compares with something, as in `matches!(kind, PointerKind::Move)`, does not count. A tool that snaps answers from its last snap, which counts only while the fonts stay the same. Call `vectorcraft_text::FontDb::global().wait_for_installed()` before the move, in a function that moves and asks when several tests do it.
- `render-origin`: a test draws a part of a view with `Affine::translate(…) * view`, and compares its pixels exactly with those of the whole `view`. Coordinates round differently from another origin, so a pixel on an edge or in a gradient can be one level away on some processors. Compare to within one level where a pixel differs from its neighbors, as `assert_drawn_alike` in `crates/render/src/tests/changed.rs` does, or draw both from one origin. The rule reports pixels that `copy_from_slice` puts in a frame compared whole, and pixels compared one by one in a loop over a range, also when a function gets the whole view as `&Rendered` from another function of the file. It does not report single sample points.

### Values that depend on fonts or the processor

- `value-skip`: a test returns when a value it computed does not fit, and only a comment says why. No log shows the comment, so the test passes without checking anything on a build with other fonts. Build the input so that the value is always there and `expect` it, or print `SKIPPED: …` before the return. The output of a test that passes shows only with `cargo test -- --nocapture`, so use `expect` when the check has to run. The rule does not report a condition that asks for a file, a font, the environment or the platform, a condition that calls a function rather than a closure of the test, or a test that changes the permissions of a file.
- `fitted-bounds`: a test compares the `geometric_bounds()` of art that a projection or a curve fit made (`project_leaves`, `map_smooth_within` and the others in `xtask/src/test_lint/fitted_bounds.rs`) exactly with a `Rect::new` of numbers. The edges round in the last bits, so they can differ between processors. Assert that each edge is within `1e-9` of its number. The rule does not report a comparison with the bounds of other art.
- `exact-rounding`: a test leaves no room for rounding between two results that are calculated in different ways. It reports an assertion on `a.contains_rect(b)`, or an `assert_eq!` of `a.union(b)` with `a`, when both boxes are measured from art (`geometric_bounds()`, `visual_bounds()`, `cull_bounds(…)` and the others in `xtask/src/test_lint/exact_rounding.rs`), and an `assert_eq!` of a value that the test reads with a `lerp` between two others. Write `a.inflate(1e-9, 1e-9).contains_rect(b)`, or assert that the difference is small. The rule does not report boxes on the screen, a box made of numbers, `!a.contains_rect(b)`, a `lerp` at 0 or 1, or a `lerp` compared with numbers. When the two results are exact, write `// test-lint: allow exact-rounding <reason>` above the assertion.
- `session-fonts`: a test about composite fonts lays out type of two sessions with `vectorcraft_text::layout(FontDb::global(), …)`. The font database holds the composite fonts of one session at a time, so the type of one session can take its glyphs from the fonts of the other. Hold `FontDb::global().lend_document_composite_fonts(&doc.composite_fonts)` while the type of a document is laid out. The rule does not report a test that lends the fonts of a document anywhere.
- `font-version`: a test expects two reads of `dock::body_version`, `control_version`, `layout_inputs` or `shared_layout_inputs` to be equal. The app scans the system's fonts in the background, and the end of the scan changes these values, so the test fails when the scan ends between the reads. Hold `vectorcraft_text::test_fonts::steady_fonts(FontDb::global())` from before the app is made. An `assert_ne!` of two reads of `body_version` or `control_version` passes for the same reason and is reported too. The rule does not report a test that holds the fonts or waits for them before the first read, or an `assert_ne!` of the other two values. The lint fails on a hit of it.

### Moves a test does not see

After `s.execute("object.move", …)`, `assert_same_box(box_on_plane(&s, id), drawn_box(&s, id), "moved")` reads both sides from the moved object. They also agree when the command moves nothing. The lint also fails on a hit of `unseen-move`, which reports an `object.move` or `perspective.move` with `"ids"` when it is the last command of a test and every check after it compares two reads of one object. Also compare with a value from before the command, or with the place in numbers.

The rule does not report a test in which any check after the command holds a value from before it, a number, a constant, a text, a calculation, a comparison (`left(&s, id) < top(&s, id)`) or a condition that the rule cannot read, or compares the object with another one, or one part of it (`anchors(&s, id)[0]`) with another part. It reads two tuples or arrays entry by entry. It does not find a move with no check after it, one with another command between it and the check, one that a helper runs, or commands that change a size or move an anchor. When a move that does nothing would be fine, write `// test-lint: allow unseen-move <reason>` above the command.

### Elements counted in SVG

A test that counts the elements of an exported file by a guessed tag and compares the counts only with each other passes when the writer uses another tag: both counts are 0. `assert_eq!(drawn(&whole), 4 * drawn(&one))` is such a test when `drawn` counts `<rect` and `<path`. The lint also fails on a hit of `tag-count`, which reports it. Assert the exact number of the element the writer emits: `assert_eq!(whole.matches("<path").count(), 4)`.

The rule does not report a test that expects a count of the tag to equal another value, that asserts that the tag is there (`assert!(svg.contains("<mask"))`), or that expects two counts of it to differ, in the test itself or in a function of the file that it calls. A count of 0, an upper bound and `!svg.contains("<mask")` do not count, because they also pass when the tag is absent. `drawn(&one) > 0` does not show which of two tags was found, so it counts only for a single tag.

### Parameters a command does not list

Most commands refuse a parameter that their params text does not list. The commands in `UNCHECKED` of `crates/engine/src/cmd/params.rs`, and the ones whose text refers to one of those with a `…` entry, skip that check: they ignore a key that their code does not read, and can still read or refuse one that the text leaves out, as `swatch.edit` refuses `swatch` beside `paint`. `s.execute("paint.setStroke", &json!({"color": "#000000", "width": 6})).unwrap()` keeps the stroke's weight, so a test that needs a wide stroke runs with a 1 pt one. The lint also fails on a hit of `unlisted-param`, which reports each such key. Use the command that takes the parameter (`stroke.set` with `weight`) or the name the text gives it (`blend`, not `blendMode`). When the command reads the parameter, add it to the params object at the start of the text.

The rule reads the text the way the engine does, and the keys written in the `json!` of an `execute` or a `preview` that has to succeed: one followed by `unwrap()`, `expect(…)`, `?` or an `unwrap_or_else` that panics. When a function gives the error to its caller, with a `?`, with a `return` or as its value, also from a branch of an `if` or a `match`, the rule follows the calls to the one in the test. It follows an id and parameters through a function or a closure of the file, such as `run(&mut s, "paint.setStroke", json!({…}))`, and through a function that panics on a refusal and comes from an `include!` or from an import by name out of another crate of the workspace (`use vectorcraft_testkit::fixtures::exec`). The `json!` can be the value of a local that is not `mut`. It does not report a call that the test expects to be refused, a `replay`, a key that another command of the same function takes, or a command whose text leaves its keys open.

The rule also reports a key in a run whose refusal the code drops, as in `let _ = s.execute("document.psdInfo", &json!({"dataBase64": bytes, "hiddenLayers": true}));`. The engine refuses the key before the command reads anything, so a test of damaged files that drops the refusal never reads the files. [Commands that do not exist](#commands-that-do-not-exist) lists the forms that drop an error. Here only a key counts that the engine always refuses: one of a command that has the check, or one of an effect. Such a key counts also when the code gives the same parameters to another command that takes it. The exception is a function that is given the parameters and runs only one of the two commands: each is in a branch of its own of an `if` or a `match`, or the function returns after the first one. A `return` with a `cfg` of its own, such as `#[cfg(unix)]`, does not count. Two branches in a loop are no exception, because the loop can run both. Around a run that can fail on its input, write `no_panic(…)` of `vectorcraft_testkit::fixtures`. It fails the test when the command panics, when no command has the id and when the engine refuses a key, also in a step of an `action.batch`, and it gives every other answer back.

For `effect.apply` and `appearance.addEffect`, the rule also checks the keys of `params` against the effect that `effect` (or `id`) names: `s.execute("effect.apply", &json!({"effect": "threeD.extrude", "params": {"position": "front"}}))` is refused, because the effect does not take `position`. As in the engine, `id` names the effect when `effect` is `null` or another value that is no text. The keys that an effect takes are the ones in the `{…}` of its params text and in its defaults, both read from its declaration in `crates/effects/src`. An effect whose id, text or defaults are not written there as literals or constants is not checked, and neither is a plug-in's.

Apart from the functions that it takes from an `include!` or an import, the rule reads one file at a time: it reports a key in a function that gives the error to its caller with a `?` and that only other files call, even when a test there expects the refusal. Functions that call each other count as called by other files when nothing else in the file calls them. A call that did not change is reported too when the rule did not report it before the change. For example, a changed import gives its function to one that needs the command to succeed, or the command loses the parameter in a change that also edits the file of the call. To give such a key on purpose, write `// test-lint: allow unlisted-param <reason>` on the line above it.

`cargo xtask command-params`, a step of `cargo xtask ci`, checks the whole workspace, because an edit of a params text can break a test that the change does not touch. It fails on each hit of `unlisted-param`, of `unknown-command`, of `unread-params` and of `missing-param` ([Code that the pull request's checks refuse](#code-that-the-pull-requests-checks-refuse)), and on each parameter that the code of a command reads and its text does not list. `Session::execute` refuses such a parameter, or for a command in `UNCHECKED` the text hides it. Only the `{…}` at the start of the text, and one that follows it after `or` or `|`, lists parameters: a key that the prose after it describes is refused too. The step reads a text with the engine's own code (`crates/engine/src/cmd/params/text.rs`).

The step follows the second parameter of the function or closure that runs a command, `p`, into the engine's functions that take it as `p` or `&p`, and reports `p.get("key")`, `p.contains_key("key")` and `p["key"]`, also with the key in a constant or given to a function (`bool_or(p, "key", false)`). It does not report a read that a command which lists the key reaches too, or that other code can reach: a function that the engine also calls with a value of its own, or that it passes as a value. It does not follow a method (`self.apply(p)`), and it leaves out a read that code leaves to saved steps (`if s.replaying() { … }`, or after `if !s.replaying() { return … }`), because saved steps can hold keys that `execute` refuses.

The lint also fails on a hit of `unread-params`, which reports a command of the engine whose params text cannot be read. Each entry of the `{…}` starts with a key, and a comma outside brackets, quotes and backticks starts the next entry. In `{ids?: two or more objects, in any order}`, `in any order` is no key, so `execute` accepts any parameter of a command without a parameter schema. Put such a note between brackets: `{ids? (two or more objects, in any order)}`. The rule also reports a text that is not a string literal, a constant of the file or a `concat!` of these. The text can be away from the command, so a change of any line of the file counts. To keep such a text on purpose, write `// test-lint: allow unread-params <reason>` on the line above the command's id.

### Commands that do not exist

`s.execute("object.setStrokeWidth", &json!({"width": 0})).ok()` does nothing, because no command has that id: the test passes without the step. With `unwrap()` it fails. The lint also fails on a hit of `unknown-command`, which reports the id. Use the id that a `cmd!(…)` in `crates/engine/src` declares, with the parameters that its text lists, and check the result: `s.execute("stroke.set", &json!({"weight": 0})).unwrap()`. In a test of the refusal, check the error with `unwrap_err()`.

The rule reads the runs that `unlisted-param` reads, and the ones whose error the code drops: `.ok();`, `.ok()?`, `.unwrap_or_default();`, `let _ = …;`, `_ = …;` and `drop(…);`, also on a call of a function that gives the error to its caller, and on a `no_panic(…)` around the run. The id is a literal, also in a local or in an argument that a function of the file gives to `execute`. In the tests of `crates/ui-egui` the rule also reads `app.run("file.save", …)`. That id can also be a command of the app: one that `crates/mcp/src/ui_catalog.rs` lists (`cargo xtask ui-commands` writes that file), or one in `UNLISTED` of `xtask/src/test_lint/unknown_command.rs`.

In the code of `crates/ui-egui` and `crates/ui-dialogs` that ships, the rule reports an unknown id that comes before a `json!(…)`, a `&json!(…)` or a `serde_json::json!(…)`, as the first argument of a call or the first part of a tuple. In `let (command, params) = ("document.close", json!({})); app.run(command, params)`, the run fails whenever a user gets there, and the app only shows the error. Names of settings have the same form (`("security.openPassword", json!(text))`), so the rule reports an id only when a command has the same one up to the last `.`.

The rule does not report a run that the test expects to be refused, also when a function has the run with an `.ok()?` and an assertion needs the `None` of each of its calls, as in `assert!(seed(&mut s).is_none())`. An assertion that an `if`, an early `return` or a `?` can skip does not count, and neither does one with a `cfg` of its own, such as `#[cfg(unix)]`. The rule does not report a run whose result the test reads, a `replay`, the ids of installed plug-ins (`plugin.<plugin>.<command>`), or in `app.run` the ids that panels put together (`ui.<panel>.<command>`, such as `ui.swatches.…`). To run such an id on purpose, write `// test-lint: allow unknown-command <reason>` on the line above it. `cargo xtask command-params` reports each hit of the workspace, because a renamed command can break a test that the change does not touch.

### Waits and memory bounds

The lint also fails on a hit of these four rules:

- `short-limit`: a test gives the code under test a real time limit below 5 seconds, and then needs it to succeed: `fetch(url, Timeouts { read: Duration::from_millis(500) }).unwrap()` against a server of the test. A busy runner can need longer than that for a few requests. Give the code a clock that the test controls, or a limit that no runner reaches (10 seconds or more), and let a handshake end the wait. The rule reads a duration, a constant or a local in a field, an argument or an assignment whose name means a limit (`timeout`, `deadline`, `retry`, `wait` and the like), in a type named `…Limits`, `…Timeouts` or `…Budget`, and a whole number in a field such as `wall_time_ms`. It follows the value to an `unwrap()`, a `?`, an `assert!(….is_ok())` or an `Ok(…)` that a test compares it with. It does not report a test that expects the time to run out, a pace (`poll`, `debounce`), a function that mentions a clock, or one where no socket, thread, program or file lock is used. A hit on an unchanged line also fails the lint when the base did not have it, for example after the local with the time gets a shorter one. When the short limit does no harm, write `// test-lint: allow short-limit <reason>` on the line above.
- `timed-gate`: a fake, in a method of an `impl Trait for Fake`, holds a thread until the test lets it go on, and fails when a time limit runs out: `gate.recv_timeout(WAIT).expect("the test goes on")`. The limit runs while the test works on its own thread, so a busy runner fails the test. Wait with `gate.recv()`. It also ends when the test fails, because the test then drops the sender. It does not end when the test's own thread waits for the held one: nextest then names the test as `SLOW` and ends it as failed after 30 minutes, and `cargo test` does not end it. When the test is about code that must not wait, let the fake go on after a limit, `let _ = gate.recv_timeout(WAIT);`, and assert what the test saw. The rule does not report that form, a wait of the test itself (`started.recv_timeout(WAIT)`), which needs its limit, a value that the fake uses, or a `Drop`.
- `unbounded-wait`: a `while` or `loop` in test code calls `yield_now`, `sleep` or `spin_loop` until another thread has done something, with no time limit. When that never happens, the test hangs until nextest ends it after 30 minutes (`cargo test` does not end it), and the log does not say what it waited for. Use `vectorcraft_testkit::wait_until("the export to be written", || written(&file).len() == 2)`, which panics with its text after two minutes. In a crate that does not have the testkit, panic in the loop once a deadline has passed. A loop that compares the time with a limit, or that adds a number to a count in each pass and compares the count, is not reported. Neither is a loop on a thread that the test starts with `spawn(|| …)`, or a helper or a fake that holds a thread until the test sets a flag (`while !go.load(…)`), unless the test calls that helper itself.
- `fixed-bytes`: a test asserts that `Document::retained_bytes`, `retained_bytes_each` or the `bytes` of an undo step is below a number written in digits, as in `kept < 4096`. The count holds the size of `Document` and `Node`, so a new field of one of them breaks the test. Compute the bound from `size_of::<Node>()`, or compare with `d.retained_bytes(&d.clone())`, which is what an unchanged copy keeps. A lower bound and a difference of two counts are not reported.

### Waits for work that the test holds

A test can hold a part of the background work with a gate, such as `let gate = store.gated();` for the next font download. If it then waits for all of that work with `app.font_downloads.join()` before `gate.go_on()`, its thread waits for a thread that waits for the test. The test hangs, or goes on when a time limit in the gate runs out. When the held work starts in one of several frames, that happens only on some runs. The lint also fails on a hit of `held-wait`, which reports such a wait. Let the held work go on first, or wait only for the part that is not held: `app.font_downloads.join_list()` waits for the font list and not for a download.

The rule knows the gates listed in `GATES` of `xtask/src/test_lint/held_wait.rs`, each with the call that waits for its work: `gated()` with `join()`, `HeldLoad::new` with `finish_plugin_loads()`, `Gate::close` with `wait_link_scan()` and `shut_gate()` with `settle()`. Add a new gate there. It does not report a wait in a function that the test calls, a wait in a closure, a wait after the test passes the gate or a clone of it to other code, or a wait after the block that has the gate. It cannot tell when the held work starts, or which session does it: move a wait that comes before the held work above the `let`, and write `// test-lint: allow held-wait <reason>` above a wait of another session.

### Comparisons that a test does not hold

A save in place compares the document's file on a thread. In a UI test, `app.saves.hold_answers = true` keeps an answer that comes while the next save or pick starts, so that the save is still pending when the command returns. The next frame of the app takes the answer, and so does `wait_for_checks`. With `app.saves.hold_answers = false`, the thread can answer before the test reads `io::save::checking(&app, uid)`, so a test that asserts that the comparison is still pending fails on some runs. The lint also fails on a hit of `unheld-answer`, which reports such an assertion. Set `hold_answers = true` before each save or pick whose comparison has to be pending, make the assertion before the app draws a frame or calls `io::save::pump`, and call `wait_for_checks` after it.

The rule reads the block that turns `hold_answers` off, up to the next assignment of it or the next `wait_for_checks` or `wait_for_answers`, and only the reads that come after another call there. It does not report a read that has to be false, as in `assert!(!pending)`, a test that never sets `hold_answers`, or a block that sets it to another value earlier. When the comparison cannot answer early for another reason, write `// test-lint: allow unheld-answer <reason>` on the line above the read.

### Refusals in a loop over commands

A test can run several commands from a list, each with parameters that work, and check in the same loop that all of them refuse a bad value. `assert!(s.execute(cmd, &json!({"patterns": "no"})).is_err())` does not check that when one of the commands also needs a `width`: the command is refused because the width is missing, and the check passes even when the command ignores `patterns`. The lint also fails on a hit of `bare-refusal`, which reports a refusal whose `json!` has a parameter that no row of the list has and lacks one that a row has. Clone the parameters of the row and change only the one that has to be refused:

```rust
let mut bad = p.clone();
bad["patterns"] = json!("no");
assert!(s.execute(cmd, &bad).is_err(), "{cmd}");
```

The rule reads lists written in the test whose rows give the command's id and its parameters, and refusals that the test or a function of the file checks only with `assert!(….is_err())`. It does not report a test that reads the error with `unwrap_err()`, a call that also takes the parameters of the row, a function that adds the bad parameter to others or changes the parameters it gets before it runs the command, or a `json!` that has only parameters of the rows, which can be there to check a missing one. When every command of the list works without parameters, write `// test-lint: allow bare-refusal <reason>` on the line above the refusal.

### Controls a test finds by name

egui keeps the nodes of an accessibility tree in a hash map and lists them in the order of the map. When a dialog and the panel under it both have a control named `Continue`, `nodes.iter().rfind(|(_, n)| n.label() == Some("Continue"))` finds either of them, and not always the one drawn last. The lint also fails on a hit of `last-by-name`, which reports a `rfind`, `rposition`, `last()`, `next_back()`, `pop()`, or a `rev()` before a `find`, that takes a control by its label from the nodes, from a local with a list of them, or from a function of the file that lists them. Look for the control among the nodes inside the dialog, or keep the controls of the name in a local and assert that there is one: `assert_eq!(found.len(), 1)`. The rule does not report a pick by place or size, such as a `max_by`, a list that the test or the function sorts, a function that goes from one control to its `children()`, or a `find` from the front. Write `// test-lint: allow last-by-name <reason>` on the line above the call when it does not matter which control the test takes.

### Values, messages and frames a test loses

The lint also fails on a hit of these ten rules:

- `hidden-error`: `assert!(s.execute(id, &params).is_ok())` fails without the error, so a log from another system does not say what went wrong. Show it in the message, `assert!(r.is_ok(), "{:?}", r.err())`, or call `unwrap` where the test checks more. The rule reads `assert!`, `debug_assert!` and `prop_assert!`, and each operand of an outer `&&`. It does not report a message that shows the result by its name (the same call in the message runs again and can give another result), the result of `catch_unwind` or of the `join()` of a thread, whose panic is in the log already, or a test with `#[should_panic]`. A test that `only-weak` finds gets no second hit, also when a comment allows that one.
- `either-outcome`: `assert!(matches!(r, Ok(_) | Err(TOO_LARGE)))` and `assert!(r.is_ok() || r.is_err())` pass when the call succeeds and when it fails, so a change from one to the other passes too. Assert the outcome that the code has for this input. The rule reports a `matches!` that takes an `Ok` and an `Err` when one of them takes any value, and an `||` of the two opposite answers about one expression. It does not report a pattern with an `if`, or one that names both values (`Ok(3) | Err(3)`).
- `dropped-parse`: a test collects parsed values with `filter_map(|t| t.parse().ok())` or `flat_map(|t| t.parse())`. A value that the code wrote wrong, such as `12pt`, is then not in the list, and the assertions about the rest pass. Leave out what is no value by what it is, then `unwrap` each parse: `d.split(' ').filter(|t| !t.is_empty()).map(|t| t.parse::<f64>().unwrap())`. The rule also reads `from_str`, `from_str_radix`, a `.parse().ok()?` inside the closure, and a function or closure of the file that is passed by name. It does not report `find_map`, or a parse with a value to use instead (`.ok().unwrap_or(0)`).
- `message-borrow`: the message of an `assert_eq!` or `assert_ne!` borrows or locks a value that a compared operand still holds, as in `assert_eq!(lefts(&panel.app()), [10.0], "{}", panel.app().ui.status)`. When the values differ, the test panics with `RefCell already mutably borrowed` instead of its message, and with a `Mutex` it hangs. Bind the compared value to a local first, or let a helper take the panel and borrow the app itself. `assert!` drops the values of its condition before it writes the message, so it is not reported.
- `dropped-frame`: `let _ = ctx.run_ui(…)` or `drop(ctx.run_ui(…))` throws away the output of an egui frame. egui panics when it drops texture changes that nobody applied, so the test fails as soon as the frame draws a new letter or image. End the call with `.textures_delta.clear()` or `.drop_without_applying_deltas()`. The rule also reports `ctx.run_ui(…).shapes`, and `let out = ctx.run_ui(…);` when the rest of the block reads only other fields of `out` or drops it: write `let mut out` and call `out.textures_delta.clear()`. Clearing both `out.textures_delta.set` and `out.textures_delta.free` counts too. An assignment to `out` drops the frame that it had, so clear that one first, unless the new value is made from it (`out = painted(out)`). An `out` that the test gives to a function or returns is not followed.
- `dropped-document`: `let t = texts(&import(&bytes).unwrap());` keeps the type of a document that ends with the statement. The fonts in a file stay in the font list only as long as a document has them, so `layout(db, &t[0])` sets the type in another font, and the test checks glyphs that the file does not give. Keep the document in a local of its own: `let doc = import(&bytes).unwrap();`, then `let t = texts(&doc);`. The rule reads the arguments of `layout`, `layout_with`, `layout_for_proof` and `layout_and_ink`. It follows them through up to four locals and through the functions of the same file that lay out a parameter. In the value of a local it looks at the call that the value starts with, and there at the first argument with an `&`. A document in an argument of the layout call itself, as in `layout(db, only_text(&open(&bytes)))`, lives until the call is over and is not reported. The rule does not follow a local that a loop or a pattern binds, or the type that a function returns from a document which it opens itself.
- `idle-frame`: a test draws the app with `tick` or `app_frame` and expects a `repaint_delay` of `Duration::MAX`, so no more frames. The app scans the system's fonts in the background and asks for a frame when the scan ends, so the test fails when that happens during the frame. Call `vectorcraft_text::FontDb::global().wait_for_installed()` before the first frame. The rule follows the functions of the same file. A wait inside an `if` still counts. It does not report a comparison that ends a loop, or a test that calls a function of another file with `settle` or `steady` in its name.
- `replaced-window`: a test opens a file or a dialog in its app and then calls `threaded(&mut app)` or `with_jobs(&mut app, …)` of the `background` test module. Both give the app a new window, and the open dialogs stay in the old one, so the test does not find them. Call `threaded_in_window(&mut app)`, which keeps the window, or give the app its jobs before the dialog opens. The rule follows the functions of the same file. It does not find a dialog that a command opens.
- `unmade-folder`: a test saves a file to a path such as `dir.file("doc/art.vectorcraft")` in a test folder it has just made, and nothing before the save names the folder `doc`. The save fails, because it makes no folders. Call `std::fs::create_dir_all(dir.file("doc"))` first. The rule does not read a `Folder` that the file defines or gets from an `include!`.
- `split-canvas`: a panel is moved to the canvas with `DockPlacement::Split`, `SplitSized`, `Tab`, `Group` or `Column`, including the functions that build those placements. The canvas takes no other panel into its frame, so the layout refuses the move. Use `DockPlacement::Edge`, or another panel as the anchor.

### Two borrows of one cell

A guard that no local holds, such as the `RefMut` of `panel.app()`, lives to the end of its statement. In `assert_eq!((text_at(&panel.app(), into), undo_steps(&panel.app())), wanted)` the second `app()` panics with `RefCell already mutably borrowed` each time the test runs, and with a `Mutex` the test hangs. It compiles, so only a run of the test shows it. The lint also fails on a hit of `double-borrow`, which reports the second of two guards of the same value (`app()`, `borrow_mut()`, `borrow()`, `lock()`, `write()`, `read()`) when at least one of them is exclusive and the first is still held. That can be in one statement, in the block of a `match`, an `if let`, a `while let` or a `for` that takes the first guard in its head, or in the block after `let app = panel.app();`. Bind the guard once and use it for both: `let app = panel.app();` in a block of its own, or `drop(app)` before the next one.

The rule does not report a guard that is gone by then: one in the condition of an `if` or an `assert!`, on the other side of `&&` or `||`, or in a block or a closure that has ended. It does not report a second guard in a closure that runs later, two fields of a struct literal, the arguments of a macro that it does not know, or a guard that a helper takes for itself. The lock of the image store in `crates/render` is the one exception: `images::store().remove(&blobs::blob_key(&blob).0)` is reported, because `blob_key` locks the store too and the test hangs. Take the key in a statement of its own first.

### Tests that another change breaks

These tests pass when they are written. A change to something else then breaks them, or takes away what they check. The lint also fails on a hit of these five rules:

- `unwalked-chunk`: a function of the test goes through the shapes of a frame, opens each `Shape::Vec` and passes over `Shape::PaintChunk`, which holds what a part of the window painted in an earlier frame. As soon as that part is painted from its chunk, the test no longer finds its text there, or passes a check that something is absent. Take the shapes from `painted_shapes` or `text_shapes` in `crates/ui-egui/src/testing/labels.rs`, or add an arm for the chunk. The rule reports a `match` that calls its own function for the `Vec`, when the function gets the `shape` of a `ClippedShape`. It does not report a walk of `Fixture::frame_shapes()`, which holds neither, or a `match` whose last arm panics.
- `role-pick`: `fixture.by_role(Role::TAB).into_iter().next()`, `tree.with_role(Role::ROW).last()` or `dialogs[0]` takes a control by its place among all controls of its role. One more control in the window changes what the test clicks. Find it by its name, or keep the list in a local and assert how many there are: `assert_eq!(tabs.len(), 1)`. The rule does not report a list that the test filters or sorts, a local whose `len()` the test reads, an index that is not a number, or a check with `first().is_some()` or `first().is_none()`.
- `next-version`: a test of a file from a later version writes the number of the next one, as in `Err(FormatError::TooNew(7))` while the format is at version 6, or `(json!({"version": 2}), "newer")`. The change that adds the version breaks it. Write `VERSION + 1` with the constant of the format, or add 1 to the version of a file that the app writes in the test. A number such as 99 stays right too, but no longer checks the first version that is refused. The rule reads a number from 2 to 19 in an expected `Err(…TooNew(…))`, and in a `"version": …` next to a text that says `newer version`, `later version` or only `newer`. It does not report a `TooNew` that the test makes itself.
- `inverted-rect`: `Rect::new(200.0, 0.0, 100.0, 100.0)` takes two corners, so it is not a square of 100 at x = 200. It has a width of -100, and `contains` holds for no point. Write the corners in order, or use `Rect::from_origin_size`. The rule does not report a rectangle that `.abs()` puts in order, a `Rect` that the file declares, or one that the test means so: the name of the test or of the local, a text in the same brackets, or a comment on the line above has a word such as `negative`, `inverted` or `flipped`.
- `undeclared-read` reads all code: a crate reads a file from the folder of another member of the workspace, with `include_str!("../../other/src/list.rs")`, `#[path = "…"]` or `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps")`, and the `reads` under `[package.metadata.craft]` in its `Cargo.toml` do not name it. CI then leaves the crate's tests out of a pull request that changes the file, and the main branch fails after the merge. Add the file or its folder to `reads`. The rule does not report a file of a crate that the crate depends on, also through others, a folder of which `reads` names a part, a file outside every member, such as a font in `assets`, or a path that a local or a function gives. It checks the changed lines of the sources, so it does not find an entry that a change takes out of `reads`.

When the test needs it so, write `// test-lint: allow <rule> <reason>` on the line above.

### Maximums of an empty list

`points.iter().map(off).fold(0.0, f64::max)` is 0.0 when there are no points, so `assert!(worst < 0.5)` passes when the code under test gives none. The lint also fails on a hit of `empty-maximum`, which reports an `assert!` that puts a number above such a maximum when the start value of the `fold` is already below that number. Assert the entries as well: `assert_eq!(points.len(), 8)` where the number is known, or `assert!(!points.is_empty())`.

The rule follows the maximum through a local and through a function or a closure of the file. It does not report a collection whose entries the test writes out, such as an array or a range. It does not report a test that shows entries either: one where another assertion reads the collection or what it comes from, or that takes an entry with `points[0]` or `points.first().unwrap()`. A second upper bound, an `.all(…)`, `!points.iter().any(…)` and `worst.is_finite()` do not count, because they pass without entries. An assertion inside a function that the test calls is not checked. When the test may have no entries, write `// test-lint: allow empty-maximum <reason>` above the assertion.

### Lengths that the type gives

After `let kept = [first(), second()];`, `assert_eq!(kept.len(), 2)` passes whatever the two functions do, because `kept` is an array of 2. The lint also fails on a hit of `fixed-length`, which reports an assertion that only compares the length of such an array with a number, or that only checks `is_empty()`. Compare the array itself, `assert_eq!(kept, [a, b])`, or what is in its entries.

The rule reads a local whose `let` gives it an array literal, a `.map(…)` of one, or a type such as `[T; 4]`. It does not report a comparison with a constant or another length, such as `assert_eq!(rows.len(), Kind::ALL.len())`, which shows that a written list is complete. It does not report a `vec![…]` or a slice either. `all-unguarded` does not count the length of an array for the lists inside it or for the items that a filter keeps: `assert!(kept.iter().flatten().all(…))` needs a check of an entry, such as `assert_eq!(kept[0].len(), 3)`. To keep the assertion, write `// test-lint: allow fixed-length <reason>` above it.

### Checks that some path is filled

`assert!(paths(&art).iter().any(|(_, fill, _)| *fill))` passes when the code under test fills the box around the shape, or another path of the page. The lint also fails on a hit of `fill-presence`, which reports an `assert!` of an `.any(…)` that looks only at the fill of each entry: the `fill` or `filled` of a tuple, or whether `x.appearance` has a fill. Check the shape of the filled path as well: compare its bounds or its edges with the expected ones, or check that its fill covers a point inside the shape and leaves out a point outside it.

The rule does not report a list that a `filter`, `skip` or `take` narrows, or a test that also asserts that no entry of another list is filled. It does not report a test that uses the list for more than its length or a second such check, for example one that loops over it, reads `paths[0]` or passes it to a function. An assertion inside a function that the test calls is not checked. When any filled path is enough, write `// test-lint: allow fill-presence <reason>` above the assertion.

### Checks that a picture has a color

`assert!(img.pixels().any(|p| p.0 == [255, 0, 0, 255]))` passes when the code under test draws the red in the wrong place. The lint also fails on a hit of `color-presence`, which reports an `assert!` of an `.any(…)` over every pixel of a picture, when the closure compares the whole pixel with a color or limits two or more of its red, green and blue. Look at the pixels where the color belongs instead: `assert_eq!(img.get_pixel(20, 30).0, [255, 0, 0, 255])`.

The rule does not report a check for any ink (`p[3] > 0`, `*p != Color32::WHITE`, or an upper limit on each channel) or for one channel, a check of a cropped picture, or a test that also asserts that no pixel of another picture has the color, as before and after a command. It does not report a test that uses the picture for anything else, for example one that reads a pixel or the size of it, compares it with another picture or passes it to a function, or a check of the paints in a list of paths or swatches. An assertion inside a function that the test calls is not checked. When the place is not known, as with random grain, write `// test-lint: allow color-presence <reason>` above the assertion.

### Edits of a stroke that is not there

`Appearance::basic(fill, stroke, width)` puts the fill in `items[0]` and the stroke in `items[1]`, also when the stroke is `Paint::None`. An effect on that `items[1]` draws nothing, so a test that means a second fill checks nothing. The lint also fails on a hit of `unpainted-stroke`, which reports `n.appearance.items[1].effects_mut()` and `edit(&mut n.appearance.items[1])` when the rule can follow `n` to an `Appearance::basic` with a fill and with `Paint::None` for the stroke. Edit the entry that has the paint, or give the object a stroke.

The rule does not report an object that has no fill either, because a symbol instance has its effects on such a row. It does not report a test that sets the stroke, replaces the entries or passes `&mut n` on, an `edit` of the same file that names a paint, assigns the entry or passes it on, or an `edit` of another file whose name says that it paints, such as `with_stroke`. When the missing stroke is the point of the test, write `// test-lint: allow unpainted-stroke <reason>` above the edit.

### Bounds of paths that draw nothing

`doc.walk(|n| if matches!(n.kind, NodeKind::Path { .. }) { boxes.extend(n.geometric_bounds()) })` takes a path without a fill and a stroke like any other. A test that compares the boxes passes when the art loses its paint, and fails when an unpainted path is added that changes nothing on the page. The lint also fails on a hit of `unpainted-bounds`, which reports a `walk` in test code whose closure keeps the bounds of the paths with `push`, `extend` or `union` and reads nothing else of an object than its kind and its bounds. Take only the paths that draw, `n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke()`, or assert in the closure that each path does. The appearance of a compound path paints its members, whose own appearance can be empty, so take the `NodeKind::Compound` there. When the test also has to notice a path without paint, keep whether each path draws next to its bounds.

The rule does not report a closure that reads the appearance, the id or the name of the object, that reads a field of the path or passes the object or its path to a function, that takes other objects than paths too, that takes only clipping paths, that has a `match`, an `else`, a `return` or a `!`, or that only counts paths. When a path without paint is the point of the test, write `// test-lint: allow unpainted-bounds <reason>` above the `walk`.

### Area type made from point type

`TextObject::point(Point::new(5.0, 60.0), …)` keeps its origin in `xf`. After `t.kind = TextKind::Area { frame: shapes::rectangle(frame) }`, `xf` moves the frame by (5, 60), so the bounds of the object in the document are not those of `frame`. The lint also fails on a hit of `moved-frame`, which reports such a change of `kind` in test code when an assertion after it compares the object, or something made with it, with the rectangle that the frame was made of or with a rectangle computed from it. Set `t.xf = Affine::IDENTITY` with the frame, or make the point type at `Point::ZERO`.

The rule finds the origin in the test or in the function of the file that makes the object. It also reads the callers of a helper or a named closure that takes the rectangle as a parameter. In a closure, it follows what the method is called on (`n.geometric_bounds().map(|b| …)`) and the arguments of a named closure. It does not report a function that reads or sets an `xf`, calls `transform` on an object or adds the origin (`frame + Vec2::new(5.0, 60.0)`). It also leaves out an assertion that uses only the width, the height or the size of the rectangle, and one that reads the `kind` or the `local_bounds` of the type. For a comparison before `xf` applies, write `// test-lint: allow moved-frame <reason>` above the change of `kind`.

### Limits and counters of one thread

A `thread_local!` value such as `TEST_MAX_OBJECTS` holds only on the thread of the test. `import_with_report` reads the file inside `with_deep_stack`, on another thread, where the limit still has its usual value and a counter of the test stays 0. The lint also fails on a hit of `thread-limit`, which reports a call between the line that sets such a value and the line that restores it, or between two reads of a counter, when the call goes to another thread: `with_deep_stack`, the `with_stack` of `crates/testkit`, a function of the crate that calls `with_deep_stack` or only returns what such a function returns, or a helper of the test's file that calls one of these. The body of a closure or a nested function counts where it runs. Call the function that does the same work on the thread that asks, such as `crate::import::read`. A limit can also be set inside the closure that the other thread runs, and a counter can be set to 0 and read inside it, with the closure returning the count.

The rule reads the values that a `thread_local!` in test code declares. The line that restores one sets it to the value from before, to `None`, or to a constant that its declaration names (`Cell::new(MAX_OBJECTS)`); any other constant is a limit of the test, and so is a value worked out from the one before (`N.get() - 1`). A `use` that names the function of a call decides which function it is. The rule does not report a function in another folder of the crate than the value, such as a call of `src/import` with a counter of `src/export`, or a function that calls `with_deep_stack` in a loop and does a part of the work on the thread that asks. It does not follow the helpers of other test files, methods, a value that a guard object sets, or a thread that the code under test starts with `std::thread`. When the thread of the call does not matter to the test, write `// test-lint: allow thread-limit <reason>` above the call.

### Guides a tool draws

`tool.snap.guides()` is what the snapping of a tool keeps, and `tool.overlays(&cx)` is what the canvas shows, which can leave a guide out or move it. The lint also fails on a hit of `private-guides`, which reports a test that reads `….snap.guides()`, itself or through a test function of the file, and calls `overlays` neither itself nor through one; a nested function or a closure that nothing uses does not count, and neither does a function of the same name in another module. Compare the labels, the lines and their places in what `overlays(&cx)` returns. The rule does not report the tests of the snapping itself, where no tool holds the `snap`. When the list is the point of the test, write `// test-lint: allow private-guides <reason>` above the call that the lint names.

### Objects a test looks up by id

A new document counts ids from 2, and `Document::insert` does not raise the count to the id of the object it takes. `bake_document` and `bake` give the art they make the next ids, so `out.node(NodeId(900))` can be a piece of another object once there is enough art. The lint also fails on a hit of `written-id`, which reports two lookups:

- A lookup by an id written out in the test, in a document that a bake made from a `Document::new`. Call `d.fix_next_id()` after the last `insert`, or `d.raise_next_id(10_000)` on the new document. The first also gives new ids to objects outside the layers, such as symbol art, when two have the same id. The second changes no id.
- A lookup of the id 1 after the test inserts an object as `NodeId(1)`. The layer of a new document has the id 1 and is found first. Give the object another id.

The rule follows a document through locals and through the functions of the file, and an id through a local, a list of numbers and a parameter. It does not report a document that it cannot follow to `Document::new`, or one that the test takes an id from with `alloc_id`. A call in a closure, such as `d.fix_next_id()`, counts only when the closure runs before the bake. A closure that a value keeps, as in `Some(|| d.fix_next_id())`, runs only where the test uses that value.

### Swatches a test adds

A new document has the default swatches of `base_swatches` in `crates/color/src/swatch.rs`, such as "Red", "Teal", "Black" and "Sunset". A link by name, `Document::swatch` and `swatch.edit` use the first swatch of the name. When a test pushes its own "Teal", it reads the default one, and `swatch.new` names the new swatch "Teal 2".

`default-swatch` reports a test that adds a swatch under such a name with `d.swatches.push(…)` or `d.swatches.extend(…)` on a new document, or with `swatch.new` when the test uses the name again after the command in a statement that mentions a swatch. Use a name the default palette lacks ("Brand", "Lagoon"). When the name itself is under test, put the swatch first with `d.swatches.insert(0, …)`, or delete the default one before the new one is added. A test that writes the numbered name ("Teal 2") is not reported, and neither is a document or a name that the rule cannot follow, such as a document from a helper of another file. To exempt a line, write `// test-lint: allow default-swatch <reason>` on it or on the line above.

### Brushes a test takes

`vectorcraft_brush::defaults()[0]` is "3 pt. Round" until someone adds a brush in front of it. The test then runs on a brush of another type, and `if let BrushKind::Calligraphic(c) = &mut lib[0].kind` skips its edit without a message. The lint also fails on a hit of `default-brush`, which reports a test that takes a brush by its position (`[0]`, `first()`, `last()`, `remove(0)`, `iter().next()`) from `defaults()` or from the `library(&d)` of a new document. It also reports an `if let` without an `else` on the `kind` of such an entry of any document's library. Look the brush up by its name, `vectorcraft_brush::find(&d, "3 pt. Round").unwrap()`, or by its kind.

The rule does not report an assertion about the name of the entry, a list that the test has changed, or an entry that it has replaced. Apart from such an `if let`, it also leaves out the library of a document that it cannot follow to `Document::new` or in which the test has stored brushes. To exempt a line, write `// test-lint: allow default-brush <reason>` on it or on the line above.

### Brushes a test stands in for

`BrushPieces` in `crates/effects/src/addons/halftone/outline.rs` gives the art that a brush paints along a path, and `None` for a stroke without a brush. The strokes in that art are drawn as well, so they come back to the same function. The lint also fails on a hit of `unread-stroke`, which reports a closure in test code such as `|path: &PathData, _: &StrokeLayer, _: &mut usize| Some(vec![…])`. It makes art for every stroke, also for those in the art, and the test passes with a stroke that has no brush. Start the closure with `stroke.brush.as_ref()?;`, and give the stroke of the test a brush.

The rule does not report a closure that reads the stroke or one whose body does not end with `Some(…)`. It does not read a closure without the types of its parameters, or a function. To exempt a closure, write `// test-lint: allow unread-stroke <reason>` on the line above it.

### Workspaces a test saves

The app refuses to save a workspace under the name of a built-in one, so `app.run("window.workspace.new", json!({"name": "Tracing"})).unwrap()` panics each time the test runs. It compiles, so only a run of the test shows it. The lint also fails on a hit of `builtin-workspace`, which reports such a call with a built-in name written out, and also `save_as(&mut app.ui, "Tracing").unwrap()`. It takes the names from `builtins` in `crates/ui-egui/src/workspaces.rs`. Use a name that no built-in workspace has, such as "Mine".

The rule does not report a call whose error the test checks, such as one with `is_err()` or `unwrap_err()`, or a call with `?`. It does not find a name that comes from a local or that a function of the test gets. To exempt a line, write `// test-lint: allow builtin-workspace <reason>` on it or on the line above.

### Lists that count their rows

Two changes that each add a row to `let changes: [(&str, Change); 33] = [ … ]` both write 34. Git merges them without a conflict, and the merged list has 35 rows and does not compile. The lint also fails on a hit of `counted-rows`, which reports a `let`, `const` or `static` in test code whose array type has a number as its length, when 8 or more rows of the list start on lines of their own. Let the compiler count the rows of a local: `let changes: [(&str, Change); _] = [ … ]`. A constant cannot have `_` there, so make it a slice: `const CHANGES: &[(&str, Change)] = &[ … ]`.

The rule does not report a list of numbers and characters, such as a matrix or the bytes of a file, a length that is a constant, or a list whose length an assertion compares with the same number (`assert_eq!(CASES.len(), 12)`). An assertion about another list of the same name, such as `Other::CASES.len()`, does not count. The assertion can name the list through its type (`<Kind>::CASES`, `<Kind as Names>::CASES`) or through an import under another name. When only some builds have that import, the name can stand for either list, except when the import is under `cfg(x)` and the assertion under `cfg(not(x))`, or the other way around. The rule compares no other pair of `cfg`s. A file that only a `#[cfg(test)] mod cases;` loads is test code. When the number of rows is fixed for another reason, write `// test-lint: allow counted-rows <reason>` above the declaration. The rule does not read code that ships, where the same merge can happen.

### Words copied from a message

A test that looks for `"keep the colors they were read with"` repeats a part of the constant that holds the warning. When another change rewords the constant, the test fails after the merge. A test that asserts the words are absent goes on passing without checking anything. The lint also fails on a hit of `copied-message`, which reports `contains`, `starts_with` and `ends_with` in test code with a text of 3 or more words and 18 or more bytes that is a part of a `const` or `static` `&str` in the shipped code of the same crate. Compare with the constant: `w.contains(INKS_KEPT)`.

The rule does not find a raw string (`r"…"`), a message that the code makes with `format!` or writes where it gives it, or a constant of another crate. When the wording is what the test is about, write `// test-lint: allow copied-message <reason>` on the line above.

### Members told by an id

`member-id` reads the code of `crates/effects` and `crates/render/src/fx` that ships. It reports a closure that compares the id of each member of an object with an id from outside, whatever the name of that id is: `members.iter().filter(|c| c.id == group.id)`. The art that an effect makes of an object has the id of that object, but every object that a live object makes, such as a step of a blend, has the id 0, and so does each object in it. The comparison is then true for all of the members. Use `is_own_paint_art`, `painted_clip_inner` or `is_piece_of`, which also tell the art with the id 0. The rule does not report a function that has `NodeId(0)` in it or a closure in that function, nor an id that is written out.

When the art always has an id of its own, write `// test-lint: allow member-id <reason>` on the line above.

### Inexact turns and silent limits

Two rules read the code that ships instead of the tests.

- `inexact-turn` reports `Affine::rotate(angle.to_radians())` and `Affine::rotate_about` with such an angle, a local that holds one, or `PI` and `FRAC_PI_2`. The cosine of 90 degrees in radians is 6e-17 and not 0, so a rectangle that is turned by a quarter turn is no longer square to the page. Use `craft_geom::rotate_deg(angle)`, which is exact at quarter turns. The rule does not report a number that is no quarter turn (`30f64.to_radians()`), an angle from `atan2`, or a transform that the code puts together from `sin_cos()`.
- `silent-cut` reports a reader of files that stops at a limit and does not say so: `if self.stops.len() >= MAX_STOPS { return; }`, or `.take(MAX_ROWS)` on a list that a `for` goes through or that is collected. Add a warning, a note or an error where the rest is left out. The rule reads files in `import` and `fileio` folders, `import*.rs`, and `crates/affinity` and `crates/freehand`. It does not report a function whose code names a warning, a note, an error or what was cut.

When the angle is never a quarter turn, or when nothing is lost at the limit, write `// test-lint: allow <rule> <reason>` on the line above.

### Time for a plug-in's events

An event of a plug-in tool and an event handler (`vc_event`) end after 200 ms, which can pass on a machine that also compiles or runs other tests. The feature `test-steady` of `vectorcraft-plugins` gives them at least a minute in test builds, except where a test sets a time of 0. The lint also fails on a hit of `plugin-time`, which reports a file whose tests make a plug-in tool or an event handler, in a crate that depends on a `vectorcraft-` crate and leaves the feature off. Turn it on in the crate's `Cargo.toml`:

```toml
[dev-dependencies]
vectorcraft-plugins = { workspace = true, features = ["test-steady"] }
```

The rule looks for a manifest with `"kind": "tool"`, for `vc_event` in a string, and for calls of `tool`, `tool_keeping_input` and `reacting` of `vectorcraft_plugins::wat`. It names the first of these places in a file. A change to any of them, or to the test around it, counts. Any other change to the file, such as one to its imports, and a parent module edit count if the file had no hit at the base. A change to `Cargo.toml` that takes the feature away counts for every hit in the crate. The rule knows the crate as `vectorcraft_plugins` and by the names that a `use` gives it, not by a name from `Cargo.toml`. A table for one target, such as `[target.'cfg(unix)'.dev-dependencies]`, does not count. Put the entry in `[dev-dependencies]`. The rule does not count the feature when only another crate turns it on, because the crate's tests can also be built without that crate, and it does not report the other kinds of plug-ins. It reads a file for the crate whose folder holds it, also when another crate includes it. When the time of the app is under test, write `// test-lint: allow plugin-time <reason>` above each such place, or above the first line of the string that holds it.

### The API level of a plug-in

A plug-in's manifest names the plug-in API level that the plug-in was made for (`"api": 3`, or 1 when it names none). The app refuses a manifest that names something a later level brought, so a test that installs the plug-in fails.

- `plugin-api` reports a manifest in test code with a key, a permission or the kind `tool` that is newer than its `api`, such as `"inputScope": "document"` with `"api": 3`. Give `api` the level in the message. The rule reads each string and each `json!` that is an object with the keys `id` and `kind`, and takes the levels from the constants of `crates/plugins`. It reads the values that are written out, and not one that other code makes (`scope.unwrap_or("document")`). It does not report a manifest whose level the text does not tell (`"api": TOOL_API`), one in a `let mut`, or one that the app is expected to refuse: the code that gets its value, also through a local or a helper of the file, expects an error from it (`unwrap_err`, `is_err` or `Err(…)`, but not `Err(e) => panic!(…)`). An `is_ok` counts as such an error unless the test says that it is true, and an `is_err` does not count when the test says that it is false (`assert!(!install(manifest).is_err())`). A change to a statement that gets the manifest counts like a change to the manifest. An error of something else in that code also leaves the manifest out, such as one of a session that got it or of a file that it was written to, unless the code takes the manifest without an error (`install(manifest).unwrap()`). It does not read the parameters of a plug-in, or a manifest that is put together from several strings. When the app does not read the manifest, write `// test-lint: allow plugin-api <reason>` on the line above.

### Searches repeated in a loop

Three rules read the code that ships instead of the tests. They report loops whose time grows with the square of what a file holds: a file with twice as many names, objects or characters takes four times as long.

- `name-scan-in-loop` reports a loop that searches a list by `name`, `key` or `family` and adds to the same list, such as `if !sheet.rows.iter().any(|r| r.name == name) { sheet.rows.push(…) }`. Keep the names in a `HashSet`, or their places in a `HashMap`, and fill it before the loop. The rule does not report a list whose length the loop compares with a constant (`kept.len() >= SavedView::MAX`), a search of a fixed number of entries (`rows.iter().take(8)`), a loop over an array or a constant, or a loop that ends when it has added an entry.
- `repeat-scan-in-loop` reports a loop that searches the list it builds to leave out repeats, such as `if !ids.contains(&id) { ids.push(id); }`, `if !rows.iter().any(|r| r.id == id) { rows.push(…) }` or `if ids.contains(&id) { continue; }`. Keep a `HashSet` next to the list and add an entry when `seen.insert(id)` is true. The rule reads `contains` for a list that grows with `push` or `push_back`, and `any` and `all` also for one that grows with `insert` or `extend`. It does not find a search with `find` or `position`. The rule makes the same exceptions as `name-scan-in-loop`. It also does not report a list whose name ends in `warnings` or `notes`, or a test that compares with `<` or `>`.
- `paired-search` reports a loop that cuts a text from its start and searches the rest of it twice on each pass, with `find`, `position` or `split_once`, when it compares the two results. In a text with many `;` and a `{` only at its end, `s.find('{')` reads the whole rest for each `;`. Search once for whichever comes first (`s.find(['{', ';'])`, or `find_any` in `crates/svg/src/import/scan.rs`). A second search that goes only up to the first result (`s[..open].find(';')`) is not reported, but it does not help such a text: `s.find('{')` still reads the whole rest on each pass. The rule does not report a text that each pass gets anew, such as a line of `text.lines()`.

None of these rules reads code that only test builds have, and none follows a search into a function that the loop calls. When something keeps the list or the text short, write `// test-lint: allow <rule> <reason>` with the limit on the line above the search.

### Print settings of a region

`PrintSettings::default()` is on Letter paper. The session knows the paper of the system's region, which is A4 in most of the world.

- `letter-paper` reports `PrintSettings::default`, called or passed on as a function, in the code that ships outside `crates/pdf`. Take the settings from `Session::default_print_settings`, or from `Session::first_print_settings` for a document that was never set up for printing. The rule does not report `..Default::default()` in a `PrintSettings { … }`, which can be there for another option than the paper. It does not find a default that only a type names, such as `let set: PrintSettings = Default::default();` or `serde_json::from_value(v).unwrap_or_default()`. When only options other than the paper are read, write `// test-lint: allow letter-paper <reason>` on the line above.

### Image files that can be a TIFF

A TIFF file can hold several images, and the first of them can be a small preview. It can also ask a decoder for much more memory than the file has bytes. `cmyk::shown_image` in `crates/doc` gives the bytes with the image that the app shows first, and `None` for a TIFF that asks for too much.

- `bare-decoder` reports a decoder in the code that ships that gets the bytes of a file as they are and can open a TIFF: `image::load_from_memory(bytes)`, `ImageReader::new(Cursor::new(bytes))`, `TiffDecoder::new(Cursor::new(bytes))`, `tiff::decoder::Decoder::new(Cursor::new(bytes))`, and `load_from_memory_with_format`, `image::load` or `ImageReader::with_format` with `ImageFormat::Tiff`. Use `cmyk::image_reader(bytes)`, or give the decoder `cmyk::shown_image(bytes)?`. Where the bytes are always of one other format, name it, as in `ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png)`: such a call refuses a TIFF and is not reported. The rule does not find a cursor or a format that comes from a local or from another function. When the bytes can be read as they are, write `// test-lint: allow bare-decoder <reason>` on the line above.

### Outlines that a clipping mask cuts

`node_outline` in `crates/tools/src/builder` gives the whole outline of a path, also where a clip group hides it. A tool that finds a click with it takes art that the user cannot see.

- `uncut-outline` reports `node_outline` in the code of `crates/tools/src` and `crates/engine/src/cmd` that ships, unless the function also uses `shape_builder_shapes`, `shown_paths`, `clip_area` or `is_masked`. `shape_builder_shapes` cuts a path to every mask around it. `shown_paths` cuts the paths inside the object it gets to the masks inside that object. Give it the outermost clip group to include all the masks. `clip_area` gives the outline that one clip group clips to. It leaves the group's members uncut. The rule does not follow an import under another name or check which object a helper gets. It does not find a function that reads the path of an object without `node_outline`, and it does not read `builder/clipped.rs`, which holds the helpers. When no mask can be around the path, or the tool changes hidden parts on purpose, write `// test-lint: allow uncut-outline <reason>` on the line above.

### Live effects in brush art

`vectorcraft_brush::reach`, `reach_within` and `reach_inside` measure how far a brush paints past a path from the definition of the brush. They leave out the live effects in the brush art, such as an Offset Path, which can paint much farther. `BrushArtBaker::reach` in `crates/effects` gives what those effects add. Code that culls or crops an object by its box needs both.

- `brush-reach` reads code that ships under `crates/`, skipping `crates/brush`. It skips `apps/`. It reports each use of the three functions through `vectorcraft_brush::`. It does not report a result compared with 0, which only asks whether there is a brush. It also does not report a function that calls `draws_live_brush_art`, `reach_past_paths`, `reach_past_paths_within`, `live_art_reach` or a method `reach` with three or more arguments, as that of `BrushArtBaker` takes. The rule does not check which object those calls get, and it does not follow an imported name. When the code draws no brush art, or its caller adds the effects, write `// test-lint: allow brush-reach <reason>` on the line above.

### Type of only white space

Type whose text is only white space can draw. Spaces and tabs with an underline or a strikethrough have a bar, a tab can have a leader, a space that starts a list paragraph has the marker of the list before it, and some fonts have a shape for a space. In `crates/effects`, `is_empty_type` tells whether a type object is empty, `type_draws` whether it draws anything, and `drawn_runs` which of its runs do.

- `blank-type` reports `plain_text()` followed by `trim()`, `trim_start()` or `trim_end()` and `is_empty()` in the code that ships. It does not find a text that is kept in a local first, or the same question about the text of one run. When only the characters matter, write `// test-lint: allow blank-type <reason>` on the line above.

### The clipping path of a group

Files keep the clipping path of a clip group or clipping layer first among its members, under the art. An open document keeps it on top and marks it, except in art that it mounts only for a time, which keeps the order of a file. Take it with `Node::clipping_path` or `Node::clipping_path_index`. For a list of members, use `clipping_path_in` or `split_clipping_path` of `vectorcraft_doc`.

- `clip-by-place` reports code that reads the first or the second child of a clip, such as `children.first()`, `children.get(..1)` or `let [clip, art] = children.as_slice()`. It reads the code that ships, without the importers and `crates/doc/src/node/ops.rs`, which holds the functions above. It looks in the code that a pattern of `Group` or `Layer` with `clip: true` leads to, in an `if` or a match guard that asks for `clip` or `n.clips()`, in `take(if n.clips() { 1 } else { … })`, and in a match arm such as `([clip, art], true)`. Code that also names one of those functions, `children_over_clipping_path` or `is_clipping_path` is not reported. The rule does not follow a list into another function or local, and it does not find a comparison of an index, such as `i == 0 && clip`. When the code has just built the group, write `// test-lint: allow clip-by-place <reason>` on the line above.

### Random values of copies

A Transform effect with Random on takes its values by the id of its object. `settle_own` in `crates/doc/src/random_transform.rs` writes the values of that id into the effect, so that a copy with another id draws the same. The steps of a blend and the copies of a repeat are drawn with the effects of their keys and sources under id 0, so `settle_own` on a key or a source moves them.

- `settled-copies` reports a call of `settle_own` in the code that ships when every object in some art gets it: a function that reads `children_mut` and calls itself, or a loop or a closure over `children_mut`. Call `random_transform::settle_for_new_ids` when the objects get other ids, or leave out what is in a blend or a repeat, as `effects::settle_random` does. The rule does not report a function that names both `Blend` and `Repeat`, or a call in an `if` or a `match`, such as one for objects with id 0. It does not know which objects the art can have. Where it can hold neither a blend nor a repeat, write `// test-lint: allow settled-copies <reason>` on the line above.

### Numbers and switches of an effect

A file can store a number of an effect as text, such as `"10 pt"`, and a switch as `1` or `0`. The effects draw with these values. They read them with the functions of `crates/doc/src/random_transform.rs`: `num` for a number with a default, `number` for one that can be missing, `flag` for a switch and `copies` for the copies of a Transform. Code that shows or compares all the parameters takes them from `effects::drawn_params`, which gives the numbers and switches that the effect draws with. Three numbers are not read from text, and the effect draws with their default instead: the `precision` of a Pathfinder effect, and `environmentRotation` and `environmentIntensity` of a 3D effect. The numbers in a list, such as the `corners` of a Free Distort, are not read from text either.

- `effect-param-read` reports a number or a switch of `params` in the code that ships that is read with `as_f64`, `as_i64`, `as_u64` or `as_bool`, or compared with `true` or `false`. Such code works with another value than the one that is drawn. It reads the field `params` of any value but a command. In `crates/doc`, `crates/effects`, `crates/eps`, `crates/eps-read` and `crates/svg` it also reads a local with the name `params` or `p`. In every crate it reads a local of any name that a `let` gives the result of `merged_params` or `upgrade_params`. It does not report a local that a `let` without `mut` gives the result of `drawn_params`. One with `mut` can take other values later, so it counts as one of `merged_params`. The rule reads each use of a name as the binding in scope there. It does not follow another local, or a list or an object inside a parameter. The table `KEEPS` in `xtask/src/test_lint/effect_param_read.rs` lists the functions that keep a direct read, with the reason. For another one, write `// test-lint: allow effect-param-read <reason>` on the line above.

### Opacity masks inside other art

When drawn art takes the place of an object, it needs the opacity mask of that object. A mask on one object in the art hides only that object.

- `nested-mask` reports a walk in the code that ships that only looks for a mask, such as `look.walk(&mut |n| masked |= n.extras().mask.is_some())`, when a later statement uses the result to decide about the mask of the whole object, such as `whole.extras().mask.clone().filter(|_| !masked)` or `if !masked { look.extras_mut().mask = Some(mask); }`. Check that the masks in the art cover all of its pieces. The rule does not follow the result into another function or another local. Where the art is always one object, write `// test-lint: allow nested-mask <reason>` on the line above.

### The box of a clipping path that an effect empties

An effect such as Offset Path can shrink a clipping path to nothing. `clip_outline` then gives an outline without segments, and `bounding_box` gives a point at the origin of the page for it. Code that takes that box for the region counts art over the origin as shown, though the clip group hides all of it.

- `empty-clip-box` reports `bounding_box` or `curve_bounds` in the code that ships when the outline comes from a call of `clip_outline` or one of its variants in the same chain of calls, as in `clip_outline(path).map(|(outline, _)| outline.bounding_box())`. A chain that asks `elements().is_empty()` of that outline before the box is not reported, whatever it does with the answer. Use `clip_region_box` in `crates/effects/src/preview.rs`, or `craft_geom::path::drawn_curve_bounds(&outline, false)` for an outline you already have: both give `None` when the clip group shows nothing. The rule does not follow an outline through a `let`, a `match` arm, another function or a closure that changes it. When the outline cannot be empty, write `// test-lint: allow empty-clip-box <reason>` on the line above.

### Shapes a boolean operation refuses

`craft_pathops::boolean` gives an empty path for shapes that cross too often to combine, and `area` gives 0 for a path it cannot resolve. A check such as `po::area(&po::boolean(&art, rule, &region, rule, BoolOp::Intersect), rule) > 1e-6` then takes art that covers the region for art away from it. `po::boolean(&art, rule, &region, rule, BoolOp::Difference).is_empty()` takes it for art that the region covers.

- `refused-boolean` reports the result of a `boolean` or `boolean_n` in the code that ships, directly or through one local, as an argument of `area` or `nonempty`, and before `.is_empty()`, `.subpaths.is_empty()`, `.bounds().is_some()` and `.bounds().is_none()`. Use `try_boolean` or `try_boolean_n` with `try_area`, and decide what the error means: a command that changes art stops with it and leaves the document as it was, and a check that must not lose art takes the shapes to overlap. The rule does not follow a second local, a parameter, a helper or a value that a branch gives, so check for those in review. Where the shapes cannot be refused, write `// test-lint: allow refused-boolean <reason>` on the line above.

### Open subpaths that a fill closes

A fill closes an open subpath with a straight line. The first anchor of an open subpath can have an incoming handle and the last one an outgoing handle, which the subpath does not draw. When code sets only `closed`, both handles bend the new edge, and the area differs from the fill.

- `bent-closing-edge` reports three forms in the code that ships: `closed` set from `encloses_area`, `subpath_without_area`, `fills_nothing`,
  `area` or `try_area`, or set to `true` in an `if` with one of them in its condition; `closed = true` for each entry of a list of `subpaths`,
  directly in the body of a `for` loop or a `for_each` or `map` closure, or in an `if !sp.closed` in that body;
  and `SubPath { closed: true, ..other }`, also with a measure as the value. Use `*sp = sp.closed_for_fill()`, or
  `path.subpaths.iter().map(|sp| sp.closed_for_fill()).collect()` for a whole path. The rule does not report code that assigns both
  `h_in` and `h_out` in the same block, code that joins ends that meet with `pop` and an assignment of `h_in`, or the subpaths of a path from
  `PathData::from_bezpath`, which has no such handles. It also does not report `closed = true` on one subpath without a measure, as Close Path and
  Join set it to keep the handles, so check for that in review. It does not follow a list of subpaths or a measure that a local holds, and it
  reads the condition of the innermost block alone. It does not check which anchors get the handles, or whether an assignment puts a subpath
  of another path into the one from `from_bezpath`. Where the handles have to stay, write
  `// test-lint: allow bent-closing-edge <reason>` on the line above.

### Looks and members that another object takes

A Transform effect with Random on takes its shares from the id of its object, and an object in an Intertwine group, a live object or a compound path has raised areas, text wrap options or a look from that container.

- `unsettled-look` reads the code that ships in `crates/doc`, `crates/effects`, `crates/eps`, `crates/flatten`, `crates/pdf`, `crates/render` and `crates/svg`. It reports `a.appearance = b.appearance.clone()` and `a.appearance = std::mem::take(&mut b.appearance)` in a function that also calls `alloc_id` or `reid`. A call to `settle_appearance`, `settle_own` or `settle_deep` before the assignment in the same function exempts it. Settle the appearance using the source object's ID so the new object draws the same. The rule does not check which object gets the new id. It does not find an appearance taken through a local or in the fields of a new object, or an id from another function. The commands of the engine are not read, because an object that a command makes takes shares of its own.
- `unsettled-members` reads the commands of `crates/engine`. It reports a `remove_many` whose objects the code uses, in a function that does not call
  `intertwine::settle_members`. The statements `d.remove_many(&ids)?;`, `let _ = d.remove_many(&ids)?;` and `_ = d.remove_many(&ids)?;` discard the
  removed objects and are exempt. The rule does not check the order of the calls, and it does not find objects taken with `remove`.

Where the object has no such effect or cannot come from such a container, write `// test-lint: allow <rule> <reason>` on the line above.

### Rarely set parts compared with their default

`NodeExtras` holds rarely set parts of an object, such as a mask, a note, or a link. Scaling, turning, or shearing most paths sets `port_frame`, the axes of the connector ports. Flattening a straight path also sets `port_segment_delta`. These fields draw nothing, but a check such as `*n.extras() == NodeExtras::default()` is then false for a plain path, and the code handles it as one with settings of its own.

- `default-extras` reports `==` and `!=` between a value named `extras` and `NodeExtras::default()`, `Extras::default()` or `Default::default()` in the code that ships. It also reports `==` and `!=` with a `NodeExtras { …, ..NodeExtras::default() }` unless it names both `port_frame` and `port_segment_delta`. The default has to stand on the right of the operator. Use `n.extras().only_ports()`, or give the compared value the `port_frame` and `port_segment_delta` of the object. The rule can exempt a comparison when a condition names a group, which has no such axes. It does not check that the group in the condition is the object being compared, and it does not follow a local that holds the default. Where the axes count, write `// test-lint: allow default-extras <reason>` on the line above.

### Messages with two values side by side

A translation is found by the English message, and the words between two values tell where the first one ends. A catalog row can't have two placeholders side by side, and it needs words of its own, so the app shows a message such as `format!("some stops were left out: {list}{more}")` in English in every language.

- `joined-values` reports a `format!` in the code of `crates` that ships whose text has two placeholders side by side and at least three words. Write one whole sentence for each case, or put words between the values. The rule does not report a placeholder named after a constant, or text with a `<`, `=` or line break. It also skips text that starts or ends as part of another text (a space, comma, semicolon or period at the start, or a space or `(` at the end). Where the interface's tests look for a message, the rule has none of these exceptions: it reports two placeholders side by side with any number of words, and a text without words of its own (`Err(format!("{e}"))`, which `e.to_string()` passes on as it is). These places are the code after `MESSAGE_MARKERS`, the message of a call in `ERROR_HELPERS`, the message of an error's variant and each value that a closure given to `.map_err` returns (a text in a condition is none), in the crates of `MESSAGE_CRATES`. The rule reads these lists, and the texts of `NOT_MESSAGES` that it leaves out, from `crates/ui-egui/src/i18n/tests.rs`. It does not read raw strings, or a message that a local holds first. For text that the interface does not show, such as a comment in a file, write `// test-lint: allow joined-values <reason>` on the line above.

### Files copied in memory

`copied-file` also reads the code that ships. It reports a function that gets bytes as a `&[u8]` and copies all of them to keep them, such as `app.file = Arc::new(bytes.to_vec())` or `DialogFile::new(bytes.to_vec())`. The caller still holds the bytes, so a large file is in memory twice. Take the file as an `&Arc<Vec<u8>>` and share it with `Arc::clone`. A type that holds the bytes itself, such as `DialogFile`, needs to store an `Arc<Vec<u8>>` to share them this way.

The rule also reports a copy that `.into()` turns into a type that shares its bytes, such as `data: native.to_vec().into()`. It reads the `bytes` field of another value in the same way as a parameter, for example `blob.bytes.to_vec().into()`, also through a local such as `let bytes = blob.bytes.as_slice();`. An image holds its file in an `Arc`, so write `blob.bytes.clone().into()`.

The rule does not report a copy of part of the bytes. It does not find a copy named by a `let` before it goes into the `Arc`. It also does not find `Arc::from(bytes)`. It does not check the type that `.into()` makes, or the type of a `bytes` field. When the bytes are few, no caller holds an `Arc`, or the copy is a buffer that the function changes, write `// test-lint: allow copied-file <reason>` on the line above the copy.

### Renderers that keep closed documents

`kept-renderer` also reads the code that ships. It reports a `static`, also in a `thread_local!`, whose type holds a `vectorcraft_render::Renderer`, such as `RefCell<Renderer>`. A renderer keeps the objects it drew for its next frames, so one in a `static` keeps the objects of a closed document. Write `thread_local! { static RENDERER: KeptRenderer = KeptRenderer::new(); }` with the `KeptRenderer` of `vectorcraft_render`, and draw with its `borrow_mut()`. When a document closes, the interface calls `release_kept_renderers`, which empties only the `KeptRenderer`s on the calling thread. A worker thread must release its own renderers.

The rule follows the imports of the file, and the type aliases, structs and enums that the file declares. It does not follow a type that another file declares or that a path names through an inline module (`preview::Cache`), and it does not read `crates/render`. It takes the arguments of a type of the file as held, so it also reports `WeakHandle<Renderer>` after `type WeakHandle<T> = Weak<T>;`. It does not find a renderer that is held in another way, such as the ones of the canvas and the render workers: the code that runs when a document closes (`crates/ui-egui/src/closed_memory.rs`) has to empty each of those by itself. When a renderer draws no part of a document, write `// test-lint: allow kept-renderer <reason>` on the line above the `static`.

### Texture caches emptied when they are full

`cleared-cache` also reads the code that ships. It reports a `clear()` anywhere in the then block of a fullness check such as `if cache.len() > 256` or `if (cache.len()) == MAX`, including inside nested blocks and closures. Equality with a literal zero is left out. A window that shows more pictures than the limit then makes all of them again on each frame, also when nobody touches the app. Keep the pictures in a `craft_ui::primitives::TextureStore`, or remove only the entries that the frame has not drawn.

The rule checks the declared types of the list and the values added to it. It looks for `TextureHandle` or a name that starts or ends with `Texture`, excluding known metadata types such as `TextureId` and `TextureOptions`. An added value also counts if it keeps the result of a `load_texture` call, including a texture loaded inside `map` and stored in a local. It does not find a limit that another function checks, a texture added through `entry`, or a map that is replaced with a new one. When the cache can be emptied, write `// test-lint: allow cleared-cache <reason>` on the line above the `clear()`.

`idle_floating_windows_make_no_textures` in `crates/ui-egui-tests-panels/src/panel_docking/idle_textures.rs` starts with a document showing one rectangle. It opens Layers and Properties in windows of their own, and in separate runs it opens Layers and a document in windows of their own. It checks for texture uploads, missing textures, changes in textures held, and queued uploads or frees while the scene is idle.

### Threads that cannot start

`thread-spawn` also reads the code that ships. It reports `std::thread::spawn` and the `spawn` of a `std::thread::scope`, called or passed on as a value (`jobs.map(thread::spawn)`). Both panic when the system can start no more threads. Start the thread with `std::thread::Builder::new().spawn(…)`, or with `.spawn_scoped(scope, …)` in a scope, and handle the error: do the work on the current thread, or report that it cannot be done.

The rule follows the imports of the file and takes a scope from the closure of `std::thread::scope`, from a parameter or a local of the type `std::thread::Scope`, or from a local that holds one. It does not report the `spawn` of another library, such as a `rayon` scope, or code that only `test` or a feature for tests (`any(test, feature = "test-access")`) turns on. Code under `any(test, windows)` ships, so the rule reads it. The rule reads the code of each system by itself, with each feature on and off, so an import or a local under a `cfg` counts only where it builds. It does not follow a path that starts with `crate::` or a name that another file exports again.

### Files read and written directly

`cargo xtask test-lint` also fails when code that ships in `crates/engine`, `crates/text`, `crates/ui-dialogs` or `crates/ui-egui` asks the file system about a path that nothing checked. It looks for calls of the functions of `std::fs`, for `File::open`, `File::create`, `File::create_new`, `File::options` and `OpenOptions::new`, for the writers of `vectorcraft_format` (`write_atomic`, `write_atomic_checked`, `write_atomic_with`, `write_new_checked` and `write_new_with`), and for `exists()`, `try_exists()`, `canonicalize()`, `read_dir()`, `read_link()` and `symlink_metadata()` of a path. In a command, read and write with the functions of `crates/engine/src/cmd/fileio/access.rs`, such as `fileio::read_file` and `fileio::write_file`, or call `file_access::check_read` or `file_access::check_write` before the first such call, `metadata` included. Read and write the app's own folders inside `file_access::unconfined`. A write there needs a check for writing too, because the file access of a script still limits it: call `fileio::write_file`, `fileio::create_dir` or `file_access::check_write_unrecorded` inside `unconfined`.

`DIRECT` in `xtask/src/test_lint/direct_files.rs` lists the calls that need no check, by function, with their number and the reason. `DIRECT_WRITES` in the same file does so for the calls that change what is on the disk, such as `create_dir_all` and `remove_file`, and a row of `DIRECT` does not allow one. When a call goes, lower its number or take the function off the list; the lint fails until the list matches. `OWN_FILES` lists the files that use only the app's own folders. Unlike the other rules, this one reads the whole of these crates on every run, not only the changed lines.

A call that changes the disk, such as `std::fs::write` or `File::create`, needs a check for writing, also where the function is passed on as a value (`map(std::fs::create_dir_all)`). Otherwise the rule accepts any check that comes earlier in the same function and in the same builds, so see for yourself that it checks the path that is opened and that a refusal stops the function. The rule does not tell whether `OpenOptions` or `File::options` opens a file for writing, so a write opened that way passes after a check for reading. It does not find `is_file()`, `is_dir()` and `metadata()` of a path, a function of `std::fs` imported by name (`use std::fs::read;`), a writer imported under another name (`use vectorcraft_format::write_atomic as save;`), or a call through another library than `vectorcraft_format`.

### Files written over an open drawing

A path from a command's params can be a link to the file of an open document. In a command that writes something else than the drawing, write such a path with `fileio::write_data_file`, or with `fileio::DataFiles` when the session changes while it writes. Both refuse the link. The interface calls `fileio::check_data_file` before it writes.

`cargo xtask test-lint` fails when code that ships in `crates/engine` calls `write_file`, `write_file_leaving`, `write_file_with` or `write_or_return` of `fileio`, unless the call is inside `file_access::unconfined` or its function is in `CHECKED` in `xtask/src/test_lint/drawing_write.rs`, with the number of its calls and what keeps the drawing there. When a call goes, lower its number or take the function off the list. The rule reads all of the engine on every run. It does not find a writer that is passed on as a value or imported under another name.

### Random values

A key, a salt, a token or an id that no other run may get comes from `getrandom::fill` or `getrandom::u64`. Both give random numbers on each system and in the browser, and an error when there are none. Return the error, or leave out what needs the value.
To build for `wasm32-unknown-unknown`, a program must select a `getrandom` source, as the web app does with the `wasm_js` feature.
`cargo xtask wasm` fails when the web app, its plug-in worker or the web panels do not select that source, or when the engine selects it without its default features.

`random-source` reads the code that ships and reports two things:

- A value made from `SystemTime::now()`, `now_unix()` or `std::process::id()`. The value goes into a name with the word `entropy`, `guid`, `id`, `key`, `nonce`, `salt`, `secret`, `seed`, `token` or `uuid`, such as `let salt = …` or `seed_from_u64(…)`, or into a hash, such as `h.write_u32(std::process::id())`. The time and the process id can be the same in two runs, and a hash of them is then the same too.
- A call of `getrandom` or a `try_fill_bytes` whose error is dropped (`let _ = getrandom::fill(&mut salt);`) or replaced with another value (`getrandom::u64().unwrap_or_default()`).

The rule follows the locals of one function, also into the text of `format!("{now}")`. A parameter of a closure, a loop or a match arm has the time when the method, the loop or the `match` gives it the time, as in `now.map(|since| since.as_nanos())`, and it hides a local of its name. What the closure of a `filter` or a `find` compares gives no value, and the value of a `map` is only what its closure gives. The error of a `Result` is followed on its own: a `map` keeps it, an `ok_or` or a `map_err` gives another one, and a name gets it from `Err(e)`, `unwrap_err()` or the closure of an `unwrap_or_else`. A default is allowed for an `Option`, as in `getrandom::u64().map(Some).unwrap_or_default()`, because it gives no other value. A fallback is allowed when it stops the work, or when it gives an error, no value or a second answer of the system. The rule does not follow the time into another function or a field, does not read `Instant::now()`, and does not find an error that a `match` or an `if` drops. When the value may repeat, write `// test-lint: allow random-source <reason>` on the line above it.

`shared-method` below reports `RandomState::new()` and `RandomState::default()`.

### Command params outside their range

`number_or(p, "sides", 6.0, C)?.clamp(3.0, 1000.0)` draws a triangle for `{"sides": 2}` and returns no error. Read the param with `number_in(p, "sides", 6.0, (3.0, 1000.0), C)?`, or check a number that another reader gives with `in_range(n, "sides", (3.0, 1000.0), C)?`. For a param with only a least value, use `number_at_least(p, "radius", 0.0, 0.0, C)?` or `at_least(n, "radius", 0.0, C)?`. All four give an error that names the param and its range, and use the nearest end only while a saved step plays. Write the range in the command's params text.

- `clamped-param` reads the code of the engine's commands that ships (`crates/engine/src/cmd`), in the lines a change has. It reports a `clamp`, `max` or `min` on a number that a reader such as `number_or` or `f64_req`, or `p.get("key")`, gives in the same expression for a literal key, also after arithmetic in parentheses, in the closure of a `map` and as the fallback of `unwrap_or` or `map_or`. It does not report a value that goes into a local first or comes from a branch of an `if`, a closure's parameter that got another number or went through `in_range` or `at_least` before the limit, a number that a closure gives in place of the param (`.map(|_| 0.5)`), another value that a function or closure makes from the param, such as the length of a list, or a limited number that is only compared. When the params text says that the nearest end counts, write `// test-lint: allow clamped-param <reason>` on the line above.

### Paths written with `/`

`path-slash` reads the code that ships. It reports `replace('\\', "/")` on the text of a path from `to_string_lossy`, `to_str` or `display`, in one expression or through one local. Only Windows writes `\` between the names of a path. On other systems it is a character of a file's name, and the changed text names another file. Replace it only where `cfg!(windows)`, as `with_slashes` in `crates/ui-dialogs/src/io/export.rs` does. The rule does not follow a path that a function gets as text.

### `data:` URLs in SVG

`data-link` reads the code of `crates/svg` and `crates/effects` that ships. It reports `starts_with`, `strip_prefix` and `eq_ignore_ascii_case` with a literal that starts with `data:`. Letter case, spaces before the scheme, tabs and line breaks don't matter in a URL, so ask `vectorcraft_effects::dataurl::is_data_url`. The rule does not find a literal behind a constant. When the program wrote the URL itself, write `// test-lint: allow data-link <reason>` on the line above it.

### Links read without their namespace

`foreign-href` reads the code that ships. It reports `attribute("href")` and `attribute_node("href")`, which give the first `href` of an XML element in any namespace: `old` on `<a xlink:href="old" href="new">`. A plain `href` wins over an `xlink:href` in either order (<https://www.w3.org/TR/SVG2/linking.html#XLinkRefAttrs>). In the SVG import, take the link from `link` or `link_of` in `crates/svg/src/import/budget.rs`. The rule does not follow a name from a constant or a local. When the code has to read the link as a library does, write `// test-lint: allow foreign-href <reason>` on the line above.

### Settings of a file that cannot be used

A document opens without a value that this version cannot read, and a warning says what is missing. `vectorcraft_doc::lost` counts such values, and `vectorcraft_format::load_file` gives the warnings in `depth_notes`.

- `lost-setting` reports a `.ok()` in a function of `crates/doc` whose parameters name a `Deserializer`, unless the function calls `lost::count`. Add a field to `Lost` for a new kind of value.
- `dropped-notes` reports `vectorcraft_format::load(…)` in the commands of `crates/engine`, which gives the document without the notes. Use `load_file` and give its `depth_notes` on. The rule does not check what becomes of the notes.

When nothing the user can see is lost, or another command warned already, write `// test-lint: allow <rule> <reason>` on the line above.

### Art that replaces an object in an envelope

An envelope maps its contents from their box, so art with other bounds than the object it replaces gets another place and size, and so does the other art in the envelope. `Document::keep_envelope_sources` runs an edit and gives the envelopes around the replaced objects the box they had.

`kept-box` reads the commands of `crates/engine`. It reports `s.edit(…)`, `s.edit_keeping_template_sources(…)` and `s.edit_with_placed_backdrops(…)` in a function whose name has the word `expand`, `outline`, `outlines`, `rasterize` or `flatten`, when neither the function nor a function of the same file that the edit calls uses `keep_envelope_sources`, `keep_envelope_sources_each` or `keep_envelope_source`. The rule does not check which objects are given, and it does not find a command with another kind of name. When the edit leaves the bounds of the object as they are, or a function in another file keeps the box, write `// test-lint: allow kept-box <reason>` on the line above.

### Messages with a count

`spliced-plural` reads the code of `crates` that ships. It reports an `if` or a `match` that gives the singular or the plural of a word, such as `if n == 1 { "" } else { "s" }` or `if n == 1 { "was" } else { "were" }`, when the value goes into the text of a `format!`, `format_args!`, `write!` or `writeln!`. The catalogs translate a message as a whole, and the list for translators shows the texts in the source. Write two whole sentences, both with the count:

```rust
if n == 1 { format!("{n} page was left out") } else { format!("{n} pages were left out") }
```

The rule follows locals and, within the same file, only functions and closures whose body is one expression. It skips a value when both forms have at least three words and the format string has no letters outside its placeholders, as in `format!("{path}: {detail}")` with a complete message in `detail`. Doubled braces count as literal text. The rule does not find a form that comes from a tuple, a field or a method, and it does not read a text without a space. When no person reads the text, write `// test-lint: allow spliced-plural <reason>` on the line above.

### Art of a symbol that an instance or a line of type shows

Two rules read the code that ships for art that loses a mark or a size when code takes it apart or copies it.

- `unmarked-clip-paint` reports code in `crates/effects/src` that takes what a clipping path paints from it, with `clip_paint()`, `separate_clip` or one of its variants, and does not name `mark_clip_paint`. The effects on the fill and stroke of a symbol instance leave the paint of clipping type as it is only while that paint has the mark. The rule reads `reshape.rs` and each function that names `RowTransfer`, `MarkedStrokes`, `MarkedCharacterStrokes` or `TypeRows`. A function that gives each part to a `visit` of its caller is not reported. The rule does not check that every part gets the mark.
- `lost-symbol-size` reports a local copy of a document whose symbols get other art, in a function that does not call `keep_inline_sizes_of` on that copy. The box of that art gives a symbol in a line of type its size, so another box moves the characters after it. Call `copy.keep_inline_sizes_of(source)` with the document as it was. The rule does not follow a document that a function gets as a parameter, art that is changed through a reference to it, or a new list of symbols.

When no instance is around the art, or the new art has the same box, write `// test-lint: allow <rule> <reason>` on the line above.

### Several warnings in one reply

The interface translates the entries of a reply's `warningDetails` one by one. Without that list it looks up the whole text of `warning`, and no catalog has a row for two joined warnings. A command with several warnings joins them in `warning` and lists them in `warningDetails`.

`joined-warning` reads the code of `crates/engine` that ships and reports two things:

- A `warning` made with `join("; ")` or `join(". ")`, also through one local, when neither the same block nor a block around it sets `warningDetails` of that reply.
- A function that returns such a joined text as `Option<String>`. Return a `Vec<String>`, so the caller can list the warnings.

The rule does not report a list inside a `format!`, which is a part of one sentence. It does not find warnings that `format!` puts together (`format!("{first}; {second}")`), a separator that is not a literal, a joined text that a function returns through a local or as another type, or a `return` that leaves the function after `warning` is set and before `warningDetails` is. When the texts are parts of one sentence, write `// test-lint: allow joined-warning <reason>` on the line above.

### Methods that code has to go through

`shared-method` reports code that does by itself what a shared method does. `ROWS` in `xtask/src/test_lint/shared_method.rs` lists the methods:

| Direct call | Use instead |
|---|---|
| `app.ui.status = …` in the interface | `app.status(…)`, which counts the message and clears the previous message's command warnings, print details, and reveal error |
| `d.layers = …` in the engine's code for files and the clipboard | `cut_to_layers(doc, layers)`, which copies a document with other layers and leaves out the resources and records that the objects on them do not use. A file of one artboard keeps the resources of the whole document, so `keep_art_on` is in `keeps` |
| `alone(doc, ids)` and `all_crops(doc, ids)` of `fileio/export.rs`, which make copies for measuring | `cut_out(doc, ids, bounds, name)`, which makes the document of a file with some of the objects |
| `craft_doc::pcraft_layer_rgba`, `craft_doc::pcraft_layer_rgba_with_cancel` | `craft_doc::PcraftLayers`, which opens the file once for all its layers |
| `Text::new(caption).show(ui)` right before the control with the same caption, also one that a function makes (`whole_number(caption, …).show(ui)`) | `Field::new(caption)` around the control, in a `FieldGroup` with the fields beside it, or in a `Grid` for fields side by side |
| `egui::Grid`, `ui.columns(…)`, `ui.columns_const(…)` | `craft::ui::layout_components::Grid`, which puts its cells one under another where they do not fit beside each other |
| The host services `reveal`, `open_file`, `open_file_url`, `open_in_photocraft` and `open_in_application`, the open and reveal functions of `craft::platform::open`, and `std::process::Command::new` in the interface | `io::reveal_path`, `io::open_in_app` or `io::open_original`, which refuse a control request |
| `io::file_url` in `ui-egui` and `ui-dialogs`, for a file to open in the browser | `io::save::view_written` in `ui-egui`, which opens a written file only for a person; a dialog leaves the opening to `ui-egui` |
| `panels::color_key()` and `vectorcraft_render::color_settings_key(cms)` in `ui-egui` and `ui-dialogs`, for the key of a picture of art | `panels::picture_key()`, or `panels::picture_key_of(cms)` for a picture in the colors of its own document, which also change when a plug-in is installed or removed, and when the canvas shows pure CMYK black in another way. Add `panels::definitions(doc)` where the art can draw symbols, patterns, brushes or images by name, and `panels::node_version(node)` for the object. `COLOR_KEYS` in the same file lists the keys that stay as they are: those of colors, paints and outlines, and those with what else changes the picture beside the color settings |
| `RenderOptions::default()`, `RenderOptions { …, ..Default::default() }` and the methods of the renderer without options (`render_region`, `render_node`, `render_node_thumbnail`, `render_thumbnail` and their `_words` forms) in `ui-egui` and `ui-dialogs` | `RenderOptions::for_preview()`, or `RenderOptions::for_region_preview(white)` for an area of the document, with a method that takes options, such as `render_region_with`. Both show pure CMYK black as the canvas does (Appearance of Black › On Screen), which the defaults do not. Make the options where the picture is asked for, and not in the job that draws it. Take the color settings there too (`cms::active()`), and draw inside `cms::with_active` in the job. Pictures that do not stand for the canvas, such as a printed sheet, are in `keeps` |
| `RandomState::new`, `RandomState::default` of the standard library | `getrandom::fill` or `getrandom::u64`. In the web app `RandomState` has the same keys at each load, and it reports no error when the system has no random numbers |
| `d.reid(node)` in the commands of the engine and in `crates/addons`, `crates/effects`, `crates/flatten` and `crates/graph` | `d.reid_with_connectors(node)`, `d.reid_connector_parts(parts)` for objects copied together or `d.reid_drawn(art)` for drawn art, which attach the connectors in the copy to the objects copied with them. Copies of one path, image or type object are in `keeps` |
| `LinkBase::default()`, and the encoders of `fileio` without a base: `encode`, `encode_all`, `encode_with_notes`, `encode_with_warnings` and `pdf::encode` | `encode_all_with_base` and the others that take a base, with `LinkBase::of(st)`, or with `LinkBase::file(path)` for a file that is not open. Without a base, a linked file is not looked for beside the document, and the output gets its preview |
| `craft_pathops::area` in shipped code; tests may use it | `craft_pathops::try_area`, which gives an error for a path it cannot measure, where `area` gives 0. Decide what the error means at the call: a check that must not lose art takes the path to have an area |
| `craft_pathops::trap_band` in shipped code; tests may use it | `craft_pathops::try_trap_band`, which gives an error for shapes it cannot combine, where `trap_band` gives an empty strip. Decide what the error means at the call: a trap that cannot be made is not an edge that needs none |
| `n.extras().clip_intersect` and `n.clips_by_overlap()` of a clipping path | `n.holds_clip_overlap()`, which also finds an overlap in a group inside the clipping path, or `n.clip_area(…)` for the area it clips to |
| A read of `doc.page_knockout` | `doc.in_knockout_page(id)`, or `doc.layers_in_knockout_page()` to ask about each top-level layer. Both leave out the art of an opacity mask or a pattern that is being edited, since it is drawn apart from the page. A setting of the page itself, and a document that has no such layer, are in `keeps` |
| `vectorcraft_render::encode::held_placed_keys` in the engine | `placed_links(part)`, which also gives the links of equal files placed from other folders. Their keys have a copy number |

The two layout rows cover all shipped code in `crates/ui-egui/src/` and `crates/ui-dialogs/src/`.

To add a method, add a row with the calls that go around it, the folders the row applies to, the method and the reason. A call is written as `a::b::name` for a function or a constant, `a::b::Type { ..Default::default() }` for a literal that takes the fields it does not name from `Default::default()`, `.name()` for a method of any type, `.name(_, _)` for such a call with two arguments, `Type::new(caption) before its control` for a caption, `a.b` for any use of a field, `.b` for a use of that field of any value that is no assignment, or `a.b =` for an assignment to a field. `.a.b` and `.a.b =`, with a dot at the start, leave out a local named `a`, and `.b =` takes that field of any value. `.a().b` is any use of the field `b` of what a call of `a` gives, and the rule does not follow a local that holds it. List each path that a function has, because the rule does not follow a name that another file exports again. Write the shared item between backticks with its full path in `instead`. The rule then knows that name in a `*` import of its module, and an import around that block does not count.

The rule scans the whole repository and the normal run fails on every hit, including hits on unchanged lines. `--all` lists the hits and does not fail on them. A `// test-lint: allow` comment does not exempt a hit. A function that has to keep the direct call goes into `keeps` of the row with the reason. An entry in `keeps` is reported if its function no longer has the call.

`older` of the row lists the places that were there before the row and still have to change, with their number in each function. Do not add to it. When a change removes such a place, lower the number, or remove the entry when no place is left; the rule reports a number that is too high.

A caption counts when the next statement that uses the same `ui` gives the same text to a constructor, to `.label(…)` or to a function after its `ui`. It also counts when a function without a `ui` gets the caption and `.show(ui)` or `ui.add(…)` shows its result, directly or through a local. A string or `tl!` argument before the caption keeps such a call from being reported, but a title in a local does not. List a function that has to keep such a call in `keeps`. The control can also be in a local that this statement shows, as in `let field = TextField::new(caption, …); field.show(ui);`, or in a local that is made from it, as in `let field = field.enabled(on);`. The rule compares `ui` by the name of the local. It treats `cells[0]` and `cells[1]` as the same `ui`. A colon at the end makes no difference. `FieldLayout::Above` places the caption of a `Field` over the control. A caption in a cell of its own in a `Grid` is not reported. The rule does not find a caption whose `Text` or response goes into a local, one at the end of a closure, one that is written in another way than the name of its control, or one whose `Text` is imported under another name. When a statement gives a local another value and shows it, the rule uses the value from before the statement.

The rule checks shipped code by default. A row with `tests: true` includes test code and looks up names with the imports of all builds together.

A method row matches the name on every type, and so does a row with `.b` or `.b =`: `.layers =` reports a field `layers` of another type too. A field row with an owner does not find a field whose owner has another name, such as `let host = &mut app.services; host.reveal`, or a field taken out by a pattern, such as `let Services { reveal, .. } = services`. A field assignment row does not find changes through a method, such as `app.ui.status.push_str(…)`, through a reference, such as `std::mem::replace(&mut d.layers, …)`, or fields assigned in a destructuring pattern, such as `(app.ui.status, other) = pair`. A row with `.b` also reports a field assigned through a struct pattern, such as `Flags(doc.b) = flags`.

### Clicks that fail without a message

`app.run(id, params)` shows the error of an engine command in the status bar, and any refusal while a plug-in run holds the documents. The error that a command of the app gives itself is only returned. `app.run("ui.swatchOptions", params).ok();` then does nothing and shows nothing when the dialog can't open. Use `run_or_report(app, "ui.swatchOptions", params)` of `crates/ui-egui/src/panels.rs`, or `if let Err(e) = … { app.status(e); }`.

The lint fails on a hit of `dropped-refusal`, which reads the code of `crates/ui-egui` and `crates/ui-dialogs` that ships. It reports a statement that drops the result (`.ok();`, `let _ = …;`) of a `run` with a literal id that starts with `ui.` or that `OPENERS` in `xtask/src/test_lint/dropped_refusal.rs` lists. It also reports a call whose result is dropped of a function in `LIVE_EDITS` of that file, such as `try_live_run`, which returns why an edit is refused. The rule does not report the other commands of the app, such as `view.setZoom`, or a `run` whose id is not a literal. When the refusal needs no message, write `// test-lint: allow dropped-refusal <reason>` above the statement.

### Dialog rows and number fields that take a wrong value

`ui.dialog.set` sets the fields of an open dialog. The dialog framework checks the values of its own rows. It stores any value for a row that the app draws with `Param::custom`, unless the row has `.on_set(rule)`. The rule converts and stores the value, or returns the refusal. `crates/ui-dialogs/src/set_rules.rs` has the common ones: `set_number_in`, `set_count_in`, `set_flag` and `set_choice`. A refused number names the range it takes.

The lint fails on a hit of `unchecked-row` in the shipped code of `crates/ui-egui` and `crates/ui-dialogs`: a `Param::custom` row without `.on_set(…)` that has `.companions(…)`, or that shows a `Select`, a `Segmented` or an `id_select`, also through a function of the file. When OK refuses a wrong value itself, write `// test-lint: allow unchecked-row <reason>` above the row.

It also fails on a hit of `dropped-range` in the same code. A `NumberField` that holds a typed value within its range gives the message for it in `out_of_range`. The rule reports code that reads only the events of the field, such as `NumberField::new(…).show(ui).edit.events`. It also reports a `Param::custom` row that shows a `NumberField` and calls `cx.gesture(…)` without `cx.unparsed(typed.edit.unparsed)`: OK would then use the value from before the text. A custom row that calls `cx.unparsed(…)` passes, as it cannot pass the range message on. Allow a case with `// test-lint: allow dropped-range <reason>`.

A hit of either rule on an unchanged line also fails the lint when the base did not have it, for example after a change to a later statement that reads the field's events.

### Number fields that keep a value for the next selection

A `NumberField` keeps what the user has typed and not entered while its panel shows it. When another object is selected in between, Enter gives the value to that object. Give a field that shows a value of the selection `.edit_target(selection_target(app))`, from `crates/ui-egui/src/panels/transform.rs`: the field drops the value when the target changes. Use `shape_edit_target(app)` where the edit itself clears the selected anchors.

The lint fails on a hit of `untargeted-field`, which reads the code of `crates/ui-egui` that ships, without its dialogs. In a file that calls `apply_edits`, `apply_event`, `apply_number` or `apply_number_event`, it reports a `NumberField` made with `Bind::given`, and a `fields::size_field`, in a function that names no `edit_target`. It does not report a function that returns the field. It does not find a field without a target in a function that gives one to another field, or a field in a file that calls none of these functions. For a value that is no value of the selection, such as a preference, write `// test-lint: allow untargeted-field <reason>` above the field.

### Menu choices that stay in English

The `label()` of a type outside the interface, such as `Dither::label`, gives an English text. Translate it where a menu or a radio row shows it: `Entry::new(dither, tl!(dither.label()))`.

`english-label` reads the code of the interface crates (`crates/ui-*`) that ships. It reports a `label()` without `tl!` in the choices of `ParamKind::choice`, `ParamKind::radio` and `ParamKind::radio_with_details`, and in the label of `Entry::new`, also through a local that is the whole argument. It does not report a label that another function gets, or a file whose own `label` function translates with `tl!`. It does not find a label from a table of names, such as `TILES.iter().map(|(id, name)| Entry::new(*id, *name))`, so translate those with `tl!(*name)` as well. When the names are the same in every language, write `// test-lint: allow english-label <reason>` on the line above.

### Status messages stored in the language of the interface

The app stores a status message in English, and the status bar translates it when it draws. `app.status(tl!("No document"))` stores the translation. Agents, scripts and tests then read another text in each language, and the message stays in the old language when the language changes. Write `app.status("No document")`, or `app.status(i18n::fmt("{name} is open", &[("name", name)]))` for a message with a value. The translation of a status message is an `@msg` row. When the catalogs have a text only as a plain row, add it to `STATUS_ROWS` in `crates/ui-egui/src/i18n.rs`, and the status bar shows it by that row.

`translated-status` reads the code of the interface crates (`crates/ui-*`) and of `apps` that ships. It reports a `tl!` in the argument of `app.status(…)` or `app.status_first(…)`, or in a value that is assigned to `ui.status`, also through a local that is the whole argument. It does not report a `tl_later!`, or a `status` of anything but the app. To keep the text, write `// test-lint: allow translated-status <reason>` on the line above.

### Linked files read on the UI thread

`links.update`, `links.relink` and `links.embed` read and decode files, which freezes the window for a large file or a slow drive. In the interface, `placing::update`, `placing::relink`, `placing::relink_one` and `placing::embed` (`crates/ui-egui/src/placing.rs`) read the files on another thread first and then run the command.

`link-on-ui` reads the code of `crates/ui-egui` that ships. It reports a `run` or an `execute` of one of these commands outside the arguments of a `placing::` call. It does not report an id that is not a literal. In a function that one of the shared functions runs, write `// test-lint: allow link-on-ui <reason>` on the line above the call.

### Calls of an egui context in its own closure

`ctx.data_mut(|d| …)` locks the egui context while the closure runs. A call of the same context in the closure, such as `ctx.content_rect()` or `ctx.input(…)`, waits for a lock that is never released: a debug build panics after ten seconds, and a release build hangs. `held-context` reports such a call in the code and in the tests. Take the value before the closure, or let the closure give what the next call needs. Two calls that only read (`data`, `memory` and `options`) do not wait for each other.

The rule compares names, so it misses `ctx` inside `ui.data_mut`, and a function that the closure gives the context to. It reports a call in the closure that the context runs, also when that is a `move` closure: `ctx.data_mut(move |_| ctx.request_repaint())`. It does not report a call in a `move` closure inside that one, or in a closure or an `async` block that it returns, as in `ctx.data_mut(|_| || ctx.request_repaint())`: these can run after the lock is released. It does report a call in any other inner closure, also when that closure runs later. For such a closure, or when the two are different contexts, write `// test-lint: allow held-context <reason>` on the line above the inner call.

### Tools that snap without an outline

With Smart Guides › Object Highlighting on, the canvas outlines the object that `Tool::hover_object` gives. The method of the trait gives none, so a tool that leaves it out shows the label of a snap without the outline.

`unnamed-snap` reads the code of `crates/tools` that ships. It reports a `hover` call on a `DrawSnap` field of a tool, and a call of `snap_reference_point` or `snap_reference_point_onto` in its `impl` blocks, when the `impl Tool` has no `hover_object`. It does not find a tool that passes its `DrawSnap` to a function, or that snaps through a type of another file, and it does not compare the `cfg` of `hover_object` with that of the snap. It knows a type by its last name, so it leaves out a name that the file gives to several types or that has several `impl Tool`. If the tool must show no outline, write `// test-lint: allow unnamed-snap <reason>` on the line above the call.

### Lengths of XML names

`tag_name().name()` of `roxmltree` gives the local name of an element: `feFlood` for `<svg:feFlood>`. An offset that adds the length of it to the start of the element ends inside the written name when the element has a prefix.

`local-tag-length` reads the code that ships and reports `len()` of `tag_name().name()`, also through locals. Measure the text after the `<`, up to whitespace, `/` or `>`. If the length is no offset into the text, write `// test-lint: allow local-tag-length <reason>` on the line above.

### Names made from a document's title

A document's title can have dots of its own. `DocState::title_file_stem` takes the extension off a title that is the name of the document's file. From another title it takes off only a file extension the app knows: `Poster.svg` gives `Poster`, and `project.v2` stays whole. A title that Data Recovery gave a document without a file stays whole. `DocState::save_stem` gives the name of the document's file without its extension and, without a file, what `title_file_stem` gives. Code without the `DocState` calls `fileio::title_file_stem(title, false)`.

`cut-title` reads the code that ships. It reports `file_stem(…)` and `Path::new(…).file_stem()` of a title, and `rsplit_once`, `rsplitn`, `rsplit` and `rfind` that look for a `.` in one. A title is a local, a field or a method named `title`. The rule follows it through up to four locals of other names. The rule does not follow a title that a function gets under another name. If the text is the name of a file, write `// test-lint: allow cut-title <reason>` on the line above.

### Clickable areas without a name

A screen reader finds no role and no name on the bare response of `ui.interact(rect, id, Sense::click())`. Use a component of `craft::ui`, such as `IconButton` or `choice::Swatch`, which sets both, or call `widget_info` on the response with the role and the translated name.

`unnamed-area` reads the code of `crates/ui-egui` and `crates/ui-dialogs` that ships. It reports unnamed areas from `interact`, `interact_opt`, `allocate_response`, `allocate_rect`, `allocate_exact_size`, `allocate_at_least` and `allocate_painter` when they take clicks, drags or keyboard focus. The rule follows a sense through at most four locals. After `response.interact(Sense::click())`, a hover area counts only if it came from one of these calls.

The rule accepts `widget_info`, `labelled_by` and `accessible_name` on the response, or a `set_label` call on the node that the closure in `accesskit_node_builder` gets. `labelled_by`, `accessible_name` and `set_label` give the area only a name. Set the role too. The rule does not check the role or the name itself. The rule does not check that the naming call runs on every path of the function.

Keep an id from `next_auto_id` or `auto_id_with` in a local because the rule counts each call as another id. After `id = id.with("a")` the local holds another id too.

The rule skips a sense supplied by the caller and a response that the function returns, stores or passes on. It does not follow a response from a block, an `if` or a `match`. A hit on an unchanged line also fails the lint when the base did not have it. Removing `widget_info` can cause such a hit. When another control has the same action and a name, write `// test-lint: allow unnamed-area <reason>` on the line above the call.

### Command params of the wrong type

`str_param(p, "axis").unwrap_or("vertical")` gives the default for `{"axis": 5}`, so the command runs with a value nobody asked for and returns no error. In the engine, read an optional param with `text_param`, `trimmed_param`, `number_or`, `switch_or` or `index_opt`, or with `choice` for a fixed list of values. In the interface, use `opt_text`, `opt_texts` and `opt_bool`. They give an error for a value of another type. When a command that is recorded in actions read a param without this check in an earlier version, use `recorded_switch_or`, `recorded_text`, `recorded_number_or`, `recorded_index`, `trimmed_param` or `list_param`: they give the same error, and a saved step still plays with the default. For a list of texts, use `recorded_texts` when the earlier version left out the entries that are not strings: a saved step still leaves them out. `texts_param` refuses such an entry in a saved step too, and takes only a value that is not a list as left out. A check of the same param before one of these readers has to let the saved step through as well, unless the earlier version had that check too. A command with a parameter schema needs none of them: `Session::execute` checks new calls and saved steps against the schema before the command runs.

- `ignored-type` reads the code of the commands that ships (`crates/engine/src/cmd` and `crates/ui-egui/src/menus`), in the lines a change has. It reports a `bool_or(p, "key", …)` and an `f64_or(p, "key", …)` with a literal key, which are for params that are already checked. It also reports a `str_param` with a literal key, and `p.get("key").and_then(Value::as_…)`, when the result goes to a fallback such as `unwrap_or`, `map_or`, `is_some` or `== Some(…)`, or to a `match` that accepts `None` without an error. It reads the arms in order and checks the first one whose pattern has `None` or `_`, including as an alternative. It goes on to the next arms when that arm has a guard and returns an error, or when its guard holds only for a param that was left out. It skips an `if` that tests `is_none()` and directly returns an error. It does not report a key that the same function also gives to another call with the same params object, such as `check_numbers(p, &["size"], C)`, also when a loop or an iterator over a list of keys makes the call, a result that an `ok_or_else` or an `if let` takes, or a key that is not a literal. These do not count as such a call: a `p.get("size").is_some()`, a call in a function declared inside that function or in a closure that is not called, a call whose error the code drops (`let _ = switch_or(…);`, `switch_or(…).ok();` or `switch_or(…).unwrap_or(false)`), and another `bool_or`, `f64_or`, `str_param` or `and_then(Value::as_…)` read that does not lead to an error. When another function checked the value, write `// test-lint: allow ignored-type <reason>` on the line above.

### Hex colors with an alpha part

`Color::from_hex` reads `#ff000080` as `#ff0000`, so a command or a dialog that takes a color through it drops the alpha without an error. Read a color param with `color_value`, which refuses such a text, or refuse it with `hex_with_alpha`. Both are in `vectorcraft_color::value`.

The lint fails on a hit of `hex-alpha`, which reads the code that ships in the engine's commands (`crates/engine/src/cmd`), `crates/addons`, `crates/plugins`, `crates/script`, `crates/tools`, `crates/ui-dialogs` and `crates/ui-egui`. It reports a `Color::from_hex` or a `Srgba::from_hex` of the text of a JSON value (`v.as_str()`, `Value::String(s)`), of a dialog field (`fields.text("color")`, `FieldValue::Text(s)`) or of a param from `str_param`, `text_param`, `trimmed_param` or `opt_text`. Indexed reads like `params["color"].as_str()` count when they start with `p`, `params` or `args`. It follows the text through locals, closures and the parameters of functions in the file. A text passes when the function asks `hex_with_alpha` about the same local or the same input and key. A parameter passes when every caller checks its text. A call that only asks `.is_none()` passes too. `Srgba::from_hex` keeps the alpha, but document colors have no alpha, so the rule also reports it. Allow a color that is only shown. For text that another function checked or that the app supplies, write `// test-lint: allow hex-alpha <reason>` above the line.

The rule follows no method parameters because it reads only calls to functions and named closures. It does not read what the code does with the result of `hex_with_alpha`. It does not read what a closure in `map` returns.

A hit on an unchanged line also fails the lint when the base did not have it, for example after a change that takes the check away.

### Params read inside an edit

`Session::edit` ends typing in progress before it runs its closure. When `number_or(p, "rows", 1.0, C)?` inside the closure refuses the command, the typing has already become an undo step of its own. Read and check the params before the edit, and use the values inside it.

`param-in-edit` reads the code of `crates/engine` that ships. It reports calls and method chains that use the JSON params when their errors leave the edit closure through a `?`, a `return` or the end of the closure. A chain such as `p.get("rows").map(parse_rows).transpose()?` can pass on a parser error. The rule follows a local that borrows or clones the JSON, and a local called `params` or like the parameter that a function makes from it. The local can be inside the closure or before the edit. It takes the result of a function whose name ends in `_param` or `_or`, or starts with `parse` or `checked`, as a checked value.

The rule checks methods named `edit` or `edit_…` except those in `NO_EDIT` in `xtask/src/test_lint/param_in_edit.rs`. Add functions that run their closure after ending typing to `EDITS` in that file. `edit_counted`, `gradient::edit_characters` and their callers, including the freeform commands, can check the closure before ending typing. When an edit needs the JSON params inside its closure, write `// test-lint: allow param-in-edit <reason>` on the line above.

### Edits whose error is dropped

`Session::edit` undoes an edit whose document is nested too deep or reaches past the canvas, and returns why. A command that ignores the error leaves the art as it was and gives no reason. Return the error, or give it as a warning in the reply. When a step can have nothing to do, compare the error with the one for that case and leave out no other.

`dropped-edit` reads the code of `crates/engine/src/cmd` that ships. It reports a statement that drops the result (`let _ = …;`, `.ok();`, `drop(…);`) of:

- a method `edit` or one whose name starts with `edit_` or `execute`;
- a function in `EDITS` in `xtask/src/test_lint/dropped_edit.rs`;
- a function that gets a `&mut Session` parameter or local as an argument;
- a call that gets a closure whose last expression is the result of one of these;
- `.map(…)` of one of these.

The rule also reports a call that returns no error, such as a function that only reads the session. It does not report a method that gets the session as an argument, a function that gets it as `self` or in a field, an error that a closure gives with an early `return` or a `?`, or one that an `if let Ok(…)` or a `match` leaves out. When no error of the call matters to the user, write `// test-lint: allow dropped-edit <reason>` on the line above.

### Code that the pull request's checks refuse

Eight rules read the source for faults that the compiler, Clippy or a test finds only in a build of the whole workspace. The lint fails on a hit of any of them.

- `complex-type` reports a type that Clippy's `type_complexity` refuses, with its score. The highest score that Clippy accepts is 250. A named type, a tuple, a slice and an array count 10 times their depth, a function pointer 50 times and a `dyn` 20 times. A `dyn` whose trait takes a reference without a lifetime also counts 50 times. Give a part of the type a name with a `type` alias or a struct.
- `fixed-chunks` reports `chunks_exact(4)` and `chunks_exact_mut(4)`, also with a constant of the file in the block that declares it, which Clippy's `chunks_exact_to_as_chunks` refuses. Use `as_chunks::<4>().0` or `as_chunks_mut::<4>().0`, and `.1` for the bytes that are left over.
- `plain-appearance` reports `n.appearance = Appearance::basic(…);` and the same with `Appearance { … }`, `default`, `default_art` or `default_art_for_mode`. The `appearance` of a node is a `Shared<Appearance>`: end the value with `.into()`, or assign to `*n.appearance`. The rule reads a place that starts at a local or a call, such as `d.node_mut(id).unwrap().appearance`, and leaves out a function that names a graphic style or a struct of the file whose `appearance` is an `Appearance`, also as the `self` or `Self` of its `impl`. It does not know a struct that another file declares.
- `test-only-fn` reports a `pub(crate)`, `pub(super)` or `pub(in …)` function that only the tests of its crate use, when the change adds the function, narrows its visibility or removes its last use outside them. The build without the tests fails on it as dead code. It reads names, so a function with the name of another one that is in use is not reported.
- `dev-dependency` reports a `use`, an `extern crate` or a path of a crate in code that ships, when the `Cargo.toml` of the package has that crate only under `[dev-dependencies]`. The tests build with it, and the build without them does not find the crate. The rule reads all the code of the packages in `crates` and `apps` that have a changed source file or a changed `Cargo.toml`. A binding such as `use eframe::wgpu;` hides the crate name in relative paths, including when the binding comes from a file behind a `*` import. An `extern crate eframe as wgpu;` in the root of a library or a program hides it in all of its modules, also in `::wgpu`. A file outside `src` can be a module of the build script, so its uses of the crates of `[build-dependencies]` are not reported. It goes by the name in the manifest, so it misses a crate whose library has another name than its package.
- `missing-param` reports a run of a command in a test that leaves out a parameter the command needs, such as `s.execute("graph.create", &json!({"type": "pie"})).unwrap()` without `x` and `y`. A command needs the keys that its function reads with a `…_req` function and a `?` before anything that can end it without an error. The rule reads the runs that `unlisted-param` reads, when the `json!` is written out.
- `missing-field` reports a struct or a variant written without a field that the change adds to it, in any file of the workspace. Outside GitHub Actions it also compares the lines that the change adds with `upstream/main`, or with `origin/main` when there is no `upstream`: fetch that branch first, and merge it when the rule names a field that only it has. `--all` leaves this rule out.
- `name-clash` reports a name that a module declares twice, imports twice, or both imports and declares, such as a second `use super::pathops::Beside;` or a second `fn sized`. It reads each file, each inline module, and each `impl` and `trait`, and counts a change of either of the two. The items of an `extern "C"` block and the statics of a `thread_local!` count with those of the module around it. A module and a function can share a name, and so can two items under different `cfg` attributes. Two imports of the same path always count. An import such as `use a::size::{self};` brings a module or a type, so it also counts beside a declaration of one and beside another `{self}` import of that name. The text of any other import does not say whether it brings a type, a function or a macro, so the rule leaves it out: it does not report `struct Beside;` below `use super::pathops::Beside;`. It misses a clash that another macro makes, and one in the body of a function.

To keep such code, write `// test-lint: allow <rule> <reason>` on the line above it. For `complex-type`, an `#[allow(clippy::type_complexity)]` on the item is enough, and for `test-only-fn` an `#[allow(dead_code)]`. Both also count on the `mod` that loads the file, and at the top of a file above it. An `allow` of a group that has the lint counts too, such as `clippy::all`, `unused` or `warnings`. When a change removes such an `allow` from a file above, neither rule reports the types and functions that the change leaves as they are.

### Source files that no module loads

The compiler does not read a `.rs` file that no `mod` loads, so its tests do not run and no build fails. `unloaded-file` reports each such file of a package under `apps`, `crates` and `xtask`, at every run and whatever the change is. Load the file with a `mod`, or delete it.

A file counts as loaded when a target of the package leads to it. The targets are `src/lib.rs`, `src/main.rs`, the build script, the files of `src/bin`, `tests`, `examples` and `benches`, and the paths in `Cargo.toml`. From there the rule follows `mod name;`, `#[path = "…"]`, `cfg_attr` with a path, and `include!` of a path in the source tree. A module that a `cfg` leaves out counts as loaded.

The rule does not follow a `mod $name;` in a macro. For a file that is loaded in such a way, write `// test-lint: allow unloaded-file <reason>` on its first line.

### Tests whose files no workflow fetches

A test that reads files which the repository does not have, such as a conformance suite, skips without them: it prints `SKIPPED (no suite; run cargo xtask test262)` and passes. `never-fetched` reports such a message when no file in `.github/workflows` runs the command that it names, because the test then passes on every run and checks nothing. The rule reads all tests and all workflows at every run, so it also reports the test when a change takes the command out of a workflow. Run the command in a workflow before the test, as `.github/workflows/affinity-corpus.yml` does with `cargo xtask corpus --affinity`.

The rule reads the text of each `print!`, `println!`, `eprint!` and `eprintln!` in test code. It takes the word after `cargo xtask` and the flags right after that word, and a workflow has to run the command with all of these flags. In a workflow it looks for `cargo xtask …` and `cargo run -p xtask -- …` in the values of `run`, of `command` and of each key that ends in `-command`. A variable under `env` does not count, whatever its name is. A command that another program only gets in its arguments does not count, as in `grep 'cargo xtask test262' README.md`, `git ls-files -- cargo xtask` and `echo cargo xtask test262`. It counts after `sudo`, `timeout` and the other programs in `RUNNERS` of `xtask/src/test_lint/never_fetched.rs`, which run the command in their arguments. The commands in a shell function count when the script calls the function. The rule does not read the commands that a script or `cargo xtask ci` runs inside itself.

The rule reports a message only where the code passes over its checks: after the message, the same block has a `return`, a `continue`, a `break` or a `None`, or the function prints the message instead of running a check, as in the two branches of an `if`, or as in a loop whose pass runs the check and then ends with a `continue` before the message. It also reports a message before a `continue` or a `break` when an assertion comes after the loop, because a count of failures is 0 without the files too. A check is an assertion, a `panic!` or a call of a function that checks. The rule does not report a message when the code after it in the same block has a check or gives an `Err`. An `Err` in a pattern, as in `if let Err(e) = tidy()`, does not count. The rule does not report a test with `#[ignore = "…"]` either, because a person or a command starts that one.

To keep such a test, write `// test-lint: allow never-fetched <reason>` on the line above the message.

### Tests of a message that is gone

A test that compares with a message fails when a change words the message differently, and a check that a status does not have the old text passes whatever the code does. `removed-message` takes the messages of at least four words that the change removes from code that ships. A file that only a `#[cfg(test)] mod support;` loads does not ship, nor does an example, a fuzz target or a build script. It reports each test that compares with exactly one of these texts: with `==`, `!=`, `assert_eq!` or `assert_ne!`, or as the argument of `contains`, `starts_with` or `ends_with`.

The rule does not report a text that something in the repository can still give: another literal that has it, a `format!` template that can write it, a literal that is a part of it, or a script, a fixture or a translation with the text. It reports nothing when the change edits `Cargo.lock` or adds a line that names a crate of craft-libs, because the message can then come from there. It misses a test that has only a part of the message. `--all` leaves this rule out.

To keep such a check, write `// test-lint: allow removed-message <reason>` on the line above the text.

### Pages that name a file that is gone

`stale-path` reads the Markdown files of the repository. It reports a path between backticks, such as a file under `crates` or the folder of a crate, that the repository does not have. A change that moves or deletes a file has to correct every page that names it. A path that was already wrong counts when the change adds or edits its line, but not when the change moves the line there from a page that it deletes or renames. A copy of such a line counts. `cargo xtask test-lint --all` lists each such path, except those in a crate that the repository does not have.

The rule reads paths that start at the root of the repository. It leaves out code blocks, also in block quotes and list items, paths with a `*` or a `{…}`, folders inside a crate, files that Git ignores, and paths next to the name of a `craft-` repository or crate, such as "in craft-libs". It does not read the comments in the source files, and it does not check that a file has the test that a page names.

To keep a path, as on a page about the past, write `<!-- test-lint: allow stale-path <reason> -->` before it on its line, or at the end of the line above. A line of a paragraph that starts with a comment ends the paragraph, and Markdown shows the rest of that line without its formatting.

## When CI runs

Opening a pull request, pushing to it or reopening it starts the `gate / lint` check (`cargo xtask ci checks`), the
[light tests](#light-tests) and the checks that take a minute or two and build no part of the app: `advisories.yml`,
`house-rules.yml`, `nightly-check.yml`, `nix.yml`, `packaging-lint.yml` and `release-rpm-smoke.yml`, each for the
files it covers.

The other builds and the full tests start when a person with triage access to the repository adds a label:

| Label | What it starts |
|---|---|
| `run-ci` | The tests of the crates that the changes reach, and the platform workflows whose files the pull request changes |
| `full-ci` | The tests of every crate, the same platform workflows, and the macOS nightly build |

For a pull request from a branch named `group/…`, which joins several pull requests, both labels also start the
workspace's tests on Windows (`windows-tests.yml`). They take the place of `windows-paths.yml`, which tests the engine's
file paths on Windows for the other pull requests.

1. The author answers the review, and every review thread is resolved. An outdated thread also has to be resolved.
2. The person adds the label. The check `start / review threads` fails when a thread is unresolved or the threads
   cannot be read, and then no test starts. Its log has the number of unresolved threads and a link to each one, or
   the reason why they could not be read.
3. To start the tests again, for example after a new push or after resolving the last thread, remove the label and
   add it again. While `full-ci` is on the pull request, `run-ci` also tests every crate.

A push cancels the tests of the older commit, and does not start them for the new commit. Until they are
started, the checks have names such as `gate (not started)`, and there is no check named `gate / gate (ubuntu-24.04)`.
GitHub starts nothing for the label when the message of the pull request's last commit has `[skip ci]`; push a commit
without it first.

Pushes to `main`, the scheduled runs, the release branches and the runs started by hand on the Actions page do not wait
for a label. A new workflow that builds or tests pull requests calls `.github/workflows/start-ci.yml` in a job named
`start`, and its other jobs need that job. `packaging/check-app-specific.sh` fails when one does not.

### Light tests

The light tests are the tests of the crates that a pull request changes, on its head merged with the newest base. A
crate counts as changed when it owns a changed file, or reads one that `[package.metadata.craft] reads` in its
`Cargo.toml` names. The crates that depend on it are left to the full tests, so a pass here does not replace the check
`gate / gate (ubuntu-24.04)`.

- Every push to a pull request, from a fork too, starts them as the check
  `light tests / changed crates (ubuntu-24.04)`. The summary of the run says how many tests passed, or names the
  ones that failed. For a documentation test it says only that one failed, and the log of the run has its name. The
  label that starts the full tests skips them, and the check is then called `light tests (not started)`.
- A push whose last commit message has `[skip ci]` starts nothing. A person who can start workflows then runs the lint
  checks and the light tests by hand. The results are the commit statuses `lint` and `tests` of the head commit:

  ```sh
  gh workflow run lint.yml -f pr=<number>
  gh workflow run pr-tests.yml -f pr=<number>
  ```

- A head that conflicts with the base is tested alone when the tests are started by hand, and the status says so.
- A change of the documentation, the workflows or the assets runs no test and passes, unless a crate reads the file.
- A change of the root `Cargo.toml`, the toolchain, `.cargo` or `.config`, or one whose build and tests take longer than
  the job has time for, also runs no test here. The check passes, and its result says that the full CI tests the change.
  A crate that only reads a changed file is left out when it does not fit beside the others. `xtask/src/changed.rs` has
  the limit and the measured minutes: the engine or the interface fits alone, but not beside a changed library that the
  engine uses.
- A build or a test run that is not finished after 50 minutes is stopped. The check passes when nothing failed until
  then, and its result says how many of the tests passed. It fails when a test failed, and names it, or when the build
  had an error. A test that hangs fails when it reaches nextest's own limit of 30 minutes before that; otherwise the
  full CI finds it.
- The result also counts the tests that ended early because something was missing, such as a font. The log names them.
- The result names each new test that takes over 5 seconds, with its time, and the check still passes. A test is new
  when the change adds a function with its name to a Rust file. A test that moved without other changes, or that was
  edited in its file, is not new. A test whose name a macro makes is not found.

`cargo xtask ci changed origin/main` runs the same tests on your computer, for the committed and the uncommitted
changes of tracked files. Run `git fetch origin main` first, so that it compares with the newest base. In a clone of
your fork, where a remote named `upstream` is this repository, use `git fetch upstream main` and `upstream/main`. With
`list` after it, the command only prints the crates. It needs [cargo-nextest](https://nexte.st).

## Tests

Use `craft::keymap::Mods::to_egui(platform)` when synthesizing shortcut modifiers. `Mods::CMD` is the platform command key, and `Mods::CTRL` is physical Control. Use the fixture context's platform when simulating another operating system. Test both macOS and Windows when a shortcut distinguishes the two keys.

- `cargo xtask test` runs the workspace's unit and integration tests with
  [cargo-nextest](https://nexte.st) when it is installed (`cargo install cargo-nextest --locked`),
  otherwise with `cargo test`, and then the doctests (`cargo test --workspace --doc`), which nextest
  doesn't run. `cargo xtask ci` runs the same two as its `test` and `doctests` steps. nextest ends a
  test that runs for 30 minutes as failed (`slow-timeout` in `.config/nextest.toml`); `cargo test` has
  no such limit.
- Below each nextest run, `cargo xtask` lists the tests that passed but printed that they skip something
  (a line with `SKIPPED:`), with that line. A plain `cargo nextest run` does not show what a passing test prints. In a
  build with `CRAFT_FONTS_REQUIRED=1`, the run fails when a test misses a font of the build: its line says
  `built without …` or names `craft-fonts` or `CRAFT_FONTS_DIR`.
- On main, and on a pull request [once a label starts them](#when-ci-runs), CI builds the tests in
  one job for each group of crates in `xtask/src/gate_groups.rs`: `interface` (`vectorcraft-ui-egui`), `interface-tests` (its test
  crates), `engine` (`vectorcraft-engine`), `engine-tests` (its test crates and
  `vectorcraft-engine-test-support`), `formats` (`vectorcraft-effects`, `-eps`, `-eps-read`, `-js`,
  `-pdf`, `-render`, `-svg`, `-three-d` and `-trace`, which need neither the engine nor the
  interface) and `rest`,
  which has every crate that no other group
  names. The job of `rest` is called `gate / build (ubuntu-24.04)`. Each job runs its tests as soon as
  its own build ends. With the label `run-ci` a job tests the crates of its group that the changes
  reach, and passes without a build when they reach none. `gate / gate (ubuntu-24.04)` passes when all six
  passed. On main, once `gate / build` has passed, `gate / cache replace` shows a warning when
  the branch has no gate cache entry from after that job's start.
- `windows-tests.yml` runs the tests in the shards of `xtask/src/shards.rs`. Its last job, `test times`, writes the
  minutes of test time of each shard and every test over 60 seconds into the summary of the run. It shows a warning
  when the largest shard has over 1.5 times the minutes of the smallest, and names a shard whose times are missing or
  incomplete, which it does not compare. The warnings do not fail the run.
- The test helpers that do not need `vectorcraft-engine` are in `crates/testkit-core`, and those that
  work on a session are in `crates/testkit`, which exports the first ones too. The `-eps`, `-eps-read`,
  `-format`, `-pdf`, `-render` and `-svg` crates take `vectorcraft-testkit-core` under the name
  `vectorcraft-testkit`. A test of theirs that needs a session goes in a `vectorcraft-engine-tests`
  crate.
- `cargo xtask ci group engine` builds and runs one group as CI does, and `cargo xtask shards` lists
  the groups and fails when `.github/workflows/ci.yml` does not match them. A new crate needs no change
  there: it is in `rest` until a group names it. A group that does not test the desktop app also
  selects the package `vectorcraft`, for its features, and builds none of the app's targets. So no
  other crate's binary or integration test may have the name of one of the app's (`vectorcraft`,
  `app_it`).
- The test build leaves out the examples (`--lib --bins --tests`); clippy (`--all-targets`) still
  checks them.
- PDF open consumers compose the embedded-font preference before Text As without cloning the
  composed options again; explicit options win in both synchronous and background opens.
  `opening::tests::synchronous_and_background_pdf_open_honor_embedded_font_preferences_and_overrides`
  exercises both paths with a generated embedded font and checks rendered font ownership (#9286).
- The library tests of `vectorcraft-engine` that use only its public API are in four crates:
  `crates/engine-tests-draw` (paths, shapes, tools, transforms, snapping, blends, repeats and
  perspective), `-paint` (color, strokes, brushes, symbols, styles, effects and Expand), `-files`
  (opening, saving, placing, exporting, links, color management, print and type) and `-session`
  (commands in general, selection, layers, history, preferences, libraries, plug-ins and scripts).
  Add a new test to the crate of its area. A test that needs a private item of the engine, or a
  counter that only the engine's test build has, stays in the engine: beside the code it tests, or in
  `crates/engine/src/tests`. In the four crates, the tests of `crates/engine/src/cmd/wand.rs` are in
  `src/cmd/wand.rs` or `src/cmd/wand/tests.rs`, and the same goes for the other files of the engine.
  Helpers that more than one of the four crates uses are in `crates/engine-test-support`; helpers that
  the engine's own tests use too are in `crates/engine/src/tests/support`. Both sides compile those
  files, so a test in one runs twice, and `cargo xtask test-lint` fails on it (`shared-test`), except in
  the files of `support/shared`, which `crates/engine-test-support` includes and does not test. The
  four crates turn on the same features as the engine's dev-dependencies, so that its dependencies
  build once for all of them; `cargo xtask layers` fails when a package that both link has others in
  the Linux or the macOS build. After a change to the engine, run its own tests and those of the four crates;
  `cargo nextest run -p vectorcraft-engine-tests-draw` runs one of them.
- `crates/eps-read` reads EPS, PostScript and `.ai` editing data, and `crates/eps` writes them.
  `vectorcraft-eps` depends on the reader and exports its functions, so other crates use
  `vectorcraft-eps` alone. A test that writes a file and reads it back goes in `crates/eps`; one that
  only reads goes in `crates/eps-read`.
- The readers of image files and foreign drawings (PSD, JPEG 2000, JPEG XL, HEIF, AVIF, PCX, TGA,
  Pixar, `.pcraft`, CorelDRAW, FreeHand and Affinity) are in `crates/import`, and a test that needs
  no session goes beside its reader there. The engine's own tests that open or place such a file stay
  in `crates/engine/src/cmd/fileio` and reach the readers' counters and private items through the
  `test-access` feature of `vectorcraft-import`, which only dev-dependencies turn on.
- The part of the built-in add-ons that needs no session (cutting, packaging, print marks, cleanup,
  color masks and path tools) is in `crates/addons`, and a test that needs no session goes beside its
  module there. The `addon.*` commands and their tests stay in `crates/engine/src/cmd/addons` and
  reach the crate's counters and private items through the `test-access` feature of
  `vectorcraft-addons`, which only dev-dependencies turn on. After a change to a command, run the
  engine's tests; after a change to `crates/addons`, run both.
- The readers of plain text, RTF and Word files are in `crates/text-import`, and a test that needs no
  session goes beside its reader there. The engine places their text and pictures
  (`crates/engine/src/cmd/place.rs`, `crates/engine/src/cmd/place/pictures.rs`) and gives them its
  readers of EMF, WMF and PICT files (`vectorcraft_text_import::pictures::Readers`). Most
  tests that place or open such a file are in `crates/engine-tests-files/src/tests/textimport.rs`,
  `crates/engine-tests-files/src/tests/textimport/` and
  `crates/engine-tests-files/src/tests/docx_pictures.rs`.
- The library tests of `vectorcraft-ui-egui` that use only its public items and its test harness are in
  three crates, in files with the same paths: `crates/ui-egui-tests-panels` has those of the panels,
  their docks and the workspaces; `crates/ui-egui-tests-dialogs` has those of the dialogs, Preferences,
  the menus, shortcut editing, saving, exporting, printing and scripts; and
  `crates/ui-egui-tests-canvas` has the rest (the canvas, tools, toolbars, Control bar, shortcuts,
  add-ons, clipboard and document windows). The harness that all of them use (the app in a window of
  its own, the panel harness, scripted file pickers, key frames and painted text) is in
  `crates/ui-egui/src/testing.rs` and `crates/ui-egui/src/testing/`, behind the feature `testing`,
  which only dev-dependencies turn on, so no shipped app has it; `cargo xtask layers` fails when
  anything else does.
  `crates/ui-egui/src/testing/steps.rs` has the private items that many tests need. A function there
  only calls the private function whose path and name it has (`testing::steps::doc_windows::show`
  calls `crate::doc_windows::show`), and its methods on `VectorcraftApp` and `UiState` only return a private field
  or set it.
  Add a new test to the test crate of its area when it needs only public items and the harness. Add a function to
  `steps.rs` when about ten tests or more need the same private function. A test that names another
  private item or field, or something that exists only in the interface's own test build, stays in
  `crates/ui-egui`; do not make an item public for a test. A helper that the interface's own tests and
  one test crate use is in `crates/ui-egui/src/tests/support`; one that several test crates use, or that
  shares a file with such a helper, is in `crates/ui-egui/src/testing/`. The two checks of the engine's
  test crates, `shared-test` and the one of their features, are also for these. Inside the interface, code that runs otherwise in a test asks
  `crate::under_test()` at run time, because Cargo turns the feature on for every program of a build that
  has a test crate. After a change to the interface, run them all:
  `cargo nextest run -p vectorcraft-ui-egui -p 'vectorcraft-ui-egui-tests-*'`.
- Each crate has one integration-test binary: its test files are modules of `tests/it/main.rs`. Run
  one file's tests with `cargo nextest run -p vectorcraft-svg --test it roundtrip::` (or `cargo test`
  with the same arguments; the desktop app's is `--test app_it`). A new test file gets a `mod` line in
  `main.rs`.
- A test file stays a binary of its own (`tests/<name>.rs`) when it changes process-wide state that
  other tests would see, because `cargo test` runs a binary's tests as threads of one process (nextest
  runs each test in its own process). In `crates/engine/tests`: the Color Settings
  (`color_settings.rs`), the font database and Fonts folder (`removed_font.rs`, `font_folder.rs`,
  `font_install.rs`, `text_import_fuzz.rs`), installed plug-ins (`plugin_export.rs`, `plugin_fuzz.rs`), Trim Inner Stroke
  Lobes on Tight Curves (`trim_inner_lobes.rs`, and the file of that name in `crates/effects/tests`), the working
  directory (`open_relative_path.rs`), the allocator (`reader_growth`, which counts bytes) and every
  command run with junk parameters
  (`command_sweep.rs`); the `system_fonts` tests of `vectorcraft-text` and `vectorcraft-pdf` too. The
  fuzz files under Robustness › Fuzzing keep their own binaries, so a deeper search runs alone, and so
  do `affinity_artboards`, `affinity_text` and `affinity_corpus`, which the Affinity corpus workflow
  names.
- The dev profile builds the workspace crates with line tables only (`debug = "line-tables-only"`),
  so panics and backtraces still name file and line, and dependencies without debug info. For a
  debugger session, `CARGO_PROFILE_DEV_DEBUG=true cargo build` gives full debug info.

## Robustness: VectorCraft never crashes

A crash takes the user's unsaved work with it, and much of what the app reads is untrusted: SVG,
PDF, `.ai` and `.vectorcraft` files, pasted data, MCP and control-channel messages, command
parameters. Shipped code therefore never panics. Anything that can fail returns `Result` (or
`Option`), the caller handles or propagates it, and the user sees an error message.

### Enforced by lints

The clipboard timeout failure helper is compiled for Linux/BSD workers and unit tests; production
macOS reads synchronously. Keep helper target gates aligned with their callers instead of disabling
dead-code warnings across the workspace.

`Cargo.toml` denies these clippy lints for the whole workspace, and `cargo xtask ci` runs clippy with
`-D warnings`. The step also fails when Cargo itself warns about the workspace, for example about a key in a manifest
that it does not use. Its last step, `cargo xtask wasm`, runs clippy again for `wasm32-unknown-unknown`, which
covers the web app and the code of the other crates that only the web build compiles. The gate targets the current stable Rust (`rust-version` in `Cargo.toml` is only the
minimum that builds the app, and no toolchain is pinned): when a new stable adds lints, they are fixed
in the code:

| Banned in shipped code | Use instead |
|---|---|
| `x.unwrap()`, `x.expect("…")` | `x?`, `x.ok_or(err)?`, `let Some(v) = x else { return … }`, `if let`, `unwrap_or` / `unwrap_or_default` / `unwrap_or_else` |
| `v.last().unwrap()`, `v.pop().unwrap()` | `if let Some(l) = v.last_mut()`, `let Some((last, rest)) = v.split_last() else { … }` |
| `panic!`, `unreachable!()` in a match arm | return an error (`EngineError::Other`, `bad(C, "…")`) or a sensible default |
| `todo!`, `unimplemented!` | don't merge unfinished paths; return an error that says what isn't supported |
| `while x < end { x += step }` on floats (`while_float`, a nursery lint) | count the passes first and loop over the count, or `#[allow(clippy::while_float, reason = "…")]` on the loop with what limits its passes |
| `std::env::args()` (`disallowed-methods` in `clippy.toml`) | `std::env::args_os()`: `args` panics on an argument that is not Unicode |
| `TcpStream::try_clone()` (`disallowed-methods` in `clippy.toml`) | read and write through one handle: `&TcpStream` implements `Read` and `Write`, and `BufReader::get_ref` returns the stream it reads. On Windows, child processes inherit the copy and hold the connection open after it is closed |
| egui image loaders, image constructors, image widgets and buttons, and `include_image!` (`disallowed-methods` and `disallowed-macros` in `clippy.toml`) | the icons of `craft_ui`, or `egui::Image::from_texture`. egui's loaders remake an image drawn at more than one size when windows with different pass counts are open |

The last four also apply to tests and examples.

`clippy.toml` allows `unwrap`, `expect` and `panic` inside `#[test]` and `#[cfg(test)]` code.
Integration tests (`tests/it/main.rs` and the test files that are binaries of their own), examples
and the `testkit` and `testkit-core` crates opt out with
`#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]`. Tests use `panic!("…")`
instead of `unreachable!()`.

### Not caught by lints: avoid implicit panics too

- **Indexing and slicing:** `v[i]` and `&s[a..b]` panic when out of range. When the index comes from
  data (a file, a parameter, another document), use `v.get(i)` / `s.get(a..b)`. Slicing a `&str` also
  panics off a UTF-8 boundary.
- **Arithmetic:** integer division or `%` by zero, `usize` subtraction that can go below zero (write
  `i + 1 == n` instead of `i == n - 1`, or use `saturating_sub`), and `as` casts from non-finite floats.
- **Unbounded work:** cap counts, sizes and allocations read from input. Image dimensions, repeat
  counts, line breaks and recursion depth all need a limit.
- **Encoders and decoders:** propagate their errors. Writing an empty file is a silent failure, not a fix.

Don't silence the lint by discarding errors. `let _ = …` and `.ok()` are for failures that really
don't matter, with a comment saying why.

### The safety net

`vectorcraft_engine::guard::catch_panic` wraps every entry point:

- `Session::execute` restores the active document, selection and interaction as they were before
  the top-level command and returns `EngineError::Internal`.
- Tool events (`Session::pointer`, `tool_key`, `tool_text`) reset the tool and cancel its drag.
- The MCP server answers the request with a JSON-RPC internal error and keeps serving.
- `VectorcraftApp::logic` and `ui` lose one frame and show the error in the status bar; each
  control-channel request is guarded on its own.

The net exists for bugs, not as a substitute for `Result`. On wasm a panic aborts the app, so the
web build has no net at all.

### Fuzzing

Untrusted input has property tests that must never panic:

- `crates/engine/tests/import_fuzz.rs`: garbage, hostile and mutated SVG and PDF, and swatch
  (`.vcswatches`, `.gpl`, `.ase`), graphic style (`.vcstyles`) and flattener preset (`.vcflattener`)
  libraries, loaded and used, then rendered and exported.
- `crates/engine/tests/command_sweep.rs`: every command with junk parameters.
- `crates/format/tests/prop_format.rs`: garbage and mutated `.vectorcraft` files.
- `crates/mcp/tests/protocol_props.rs`: malformed MCP messages.

CI runs a few dozen cases each. Before touching an importer, run a deeper search, e.g.
`PROPTEST_CASES=20000 cargo test --release -p vectorcraft-engine --test import_fuzz`. When it finds a
panic, fix the code and add the input as a regular test.

Every run of the tests, in CI and on your machine, takes the inputs of its property tests from the
fixed `PROPTEST_RNG_SEED` in `.cargo/config.toml`, so running the test again repeats a failure. To try
other inputs, set the variable to another number: `PROPTEST_RNG_SEED=$RANDOM cargo test …`. The
scheduled runs of `ci.yml` and `windows-tests.yml` use the number of the workflow run as the seed. To
repeat a failure of one, copy the command with the seed from its log, or run the one test:
`PROPTEST_RNG_SEED=<seed> cargo nextest run -p <crate> <test>`. In PowerShell, set the variable first:
`$env:PROPTEST_RNG_SEED = "<seed>"`.

`cargo xtask test-lint` fails on a hit of `unseeded-random`, which reports test code that takes random
input from anywhere else: `rand::rng()`, `thread_rng()`, `from_os_rng()`, `getrandom::fill(…)`,
`RandomState::new()`, or a config with its own `RngSeed`. Start a config from
`ProptestConfig::default()` or `with_cases(…)`, or write the seed in the test
(`StdRng::seed_from_u64(7)`). When a test needs a random value, write
`// test-lint: allow unseeded-random <reason>` on the line above. The rule does not follow an import of
the code that ships into its tests. The lint also fails when `.cargo/config.toml` has no fixed seed, or
when a workflow names the variable, even in a comment. When a workflow has to name it, write
`# test-lint: allow unseeded-random <reason>` as a comment of its own on the line above.

### The installed fonts in tests

nextest runs each test in a process of its own, and the first lookup that needs the installed fonts
reads all of their files. Set `VECTORCRAFT_TEST_FONT_LISTS` to the absolute path of a folder, and each
test program saves its list of the installed fonts in a folder of its own there. Its later processes
still look for fonts in every font folder, but read only the files that are new or changed. On
Windows, each process also asks DirectWrite for the installed fonts, which opens every one of them.
The Windows test jobs set the variable. Only builds with the `test-fonts` feature of `vectorcraft-text`
and that crate's unit tests read it, and a folder that the program sets with
`vectorcraft_text::set_saved_font_list_dir` comes first. A test that checks a first scan, or that adds
or removes font files, sets a new folder there before the first lookup, so its scan reads every file.

### Time and memory in proportion to the file

`crates/engine/tests/reader_growth/cases.rs` lists files made of repeated parts for the file readers:
long lists, many small records, one long value, nested groups, long names, one shape used many times.

- The engine's `reader_growth` test reads each file at two sizes and fails when a file with four times
  the parts asks for more than 8 times the memory, or holds more at once than its case allows.
- `cargo xtask reader-growth [<words in a case's name>]` compares the memory the same way at larger
  sizes, and the times too, in release mode with a process for each read. It fails when four times the
  parts take more than 8 times as long. A case whose largest file is read in less than 100 ms is marked
  as too quick to compare: only its memory counts. The `reader-growth.yml` workflow runs the command
  every week.

For a new reader, or a new kind of repeated part, add a builder to `files.rs` (pictures, fonts and
materials are in `pictures.rs`, `.doc` files in `word.rs`, preset files in `presets.rs`) and a row to
`cases.rs`, and run the command with the case's name. A document keeps
PNG, JPEG, GIF and WebP pictures as their files have them, so the cases named "rows" of these formats
also decode the pixels.

When the reader refuses larger files at a limit of its own, the row names words of that error with
`.refused(…)`; the command fails on any other refusal. A file some of whose parts a command skips, by
its own result, counts as refused. So does a file that opens with a warning that parts are missing, or
that gives less than half of what files of two and six parts let expect.

### Exports stay within the limit on generated objects

`crates/engine/tests/reader_growth/writers.rs` holds small documents whose effects, symbols, blends,
repeats, patterns and brushes multiply each other. The test writes each of them with every exporter
that keeps art as vectors, except the ones for SVGZ files and templates, which write their art as SVG
and native files do. It also runs Save to a native file, Expand, Expand Appearance and Flatten
Transparency. It lowers the limit on generated objects (`vectorcraft_doc::live::with_max_generated`)
and compares two documents that are past it, one with four times the copies of the other. It fails
when the larger one makes more objects than the limit and more than twice as many as the smaller one,
or when it holds more memory than that many objects take and more than twice as much as the smaller one.

- Each document names the writers that still pass the limit. When you fix one, remove its name: the
  test fails while a writer that stays within the limit is named.
- Read the limit from `vectorcraft_doc::live::max_generated()` rather than `MAX_GENERATED`, so that the
  test can lower it.
- For a new kind of object that repeats other art, add a function that builds a document with it.

## Bidirectional type

Point, area and path type lay out Hebrew and Arabic with the Unicode bidirectional algorithm
(`unicode-bidi`, in `crates/text/src/layout.rs`). Each paragraph's base direction is its
`ParaStyle::direction` (Paragraph panel › Left-to-Right / Right-to-Left Paragraph Direction, shown
with Preferences › Type › Show Indic Options; `text.setFormat {direction}`), else its first strong
character. Text is shaped in logical order, right-to-left runs right to left (`shape.rs` splits
segments by bidi level and script), lines are broken in logical order and then each line's whole
shaping clusters are put in visual order. Stored text, undo and style ranges stay logical; the
caret, selection, hit testing and arrow keys follow the visual order. A paragraph with nothing
right to left in it skips the algorithm, so plain text pays nothing for it.

Alignment buttons are physical (Align Left is left in either direction). New type
(`text.create`, the Type tools) is aligned `Justify::Auto`, the start of each paragraph's direction:
Hebrew grows to the left of a point type's anchor. Imported text keeps its own alignment, and SVG
import pins the direction SVG implies (left to right unless `direction: rtl`).

Vertical type keeps its logical order down the column. SVG export writes bidirectional type
as live text with `direction`/`unicode-bidi` where the bidi algorithm puts every line in the laid-out
order, and as outlines (with a warning) otherwise and on a path; PDF and raster exports use the
laid-out glyphs. No font is bundled for these scripts: the installed fonts' fallback
covers them (the web build needs a font with that coverage).

## Verified PngSuite corpus

`cargo xtask corpus --download` fetches the 175 original PngSuite PNGs and their redistribution
license/README from [the pinned lunapaint mirror](https://github.com/lunapaint/pngsuite/tree/8cd768dd0d0063195174d0d01cacbd5a7d1e5605).
Its README identifies `png/` as the original 2017-07-19 files; converted BMP/JSON files are excluded.
Each file's SHA-256 and exact byte length are committed in `xtask/pngsuite.sha256`.

Only HTTPS downloads and redirects are allowed. The manifest admits at most 256 flat filenames,
1 MiB per file and 16 MiB total; current PNG data totals 114,649 bytes. Curl limits each download
to its expected length, with a 10-second connect timeout and 60-second transfer timeout.
Network fetching requires curl 8.4 or newer: earlier versions do not bound unknown-length
responses ([curl documentation](https://curl.se/docs/manpage.html#--max-filesize)). Verified
caches remain usable without invoking curl.
Reads are independently bounded. Files are staged under temporary filenames, checked, then
renamed into place; failed or substituted downloads never replace an existing oracle. The fetch
stops on unexpected directories/symlinks or an existing staging file rather than overwriting them.
Verified cached files need no network access. The corpus remains gitignored and optional.

The original site's plain HTTP archive is no longer fetched or extracted. To refresh the suite,
review the mirror commit, original-file list, redistribution license, sizes and hashes together;
do not replace expected hashes automatically in response to a download mismatch.

## JavaScript conformance tests

`cargo xtask test262` downloads [test262](https://github.com/tc39/test262), the ECMAScript conformance
suite, at a pinned commit, checks the archive's SHA-256 and unpacks it into `corpus/test262/`. It then runs
the tests in `crates/js/tests/test262.rs`, which parse the suite's files and run them in the script
interpreter. It also downloads `json2.js` and runs the test in `crates/js/tests/json2.rs`.
`js-conformance.yml` runs the command when the interpreter, the command or the dependencies change. In a
checkout in which the command has not run, the files are not there, and these tests print `SKIPPED` and pass.
After it has run, `cargo test -p vectorcraft-js` runs the suite too. It writes the reports described below to
the suite's folder in `corpus/test262/` and does not check their numbers.

Each group of the `test262.rs` tests writes a report, with a line for each run that fails, to a new folder in
`target/test262/`. The table in `xtask/test262-failures.txt` has the number of runs of each report, and the
number of runs that fail in each folder of the suite. The command fails when its run gives other numbers:

- More runs fail in a folder. Your change broke a test, or it runs a test that was skipped. The error names
  up to 10 such folders of each report and gives the number of the others. For each folder that it names, it
  lists up to 20 failing runs more than the table has, so at least one of them is new.
- A report has fewer runs. Your change skips tests that ran, for example because the interpreter no longer
  reads their source.
- Fewer runs fail, or a report has more runs. `cargo xtask test262 --update` writes the numbers of its run to
  the table. Commit the table with your change.

`--update` writes all the numbers of its run, including those that are worse. Fix what your change broke before
you run it. When a test in `test262.rs` fails, for example because the interpreter panicked, `--update` does not
write the table, and the error says so.

The numbers in the table are those of a run on Linux, which is where the workflow runs. `Math.sin`, `Math.exp`
and similar functions of the interpreter use the math library of the platform, so a run on Windows or macOS can
give other numbers. When the workflow's numbers differ from yours, the table has to have those of the workflow.

To see which of the runs are new, run the command on `main` as well and compare the reports of the two runs. The
command prints the path of each report. The reports are in `target/test262/` of the checkout where the command
runs or, for a commit without `xtask/test262-failures.txt`, in the folder of the suite in `corpus/test262/`.

The table does not name the tests that fail. When a change fixes one run of a folder and breaks another run of
the same folder, the numbers stay the same and the command passes.

## Highlighted-text Eyedropper (2026-10-21)

Switching from Type to Eyedropper preserves the highlighted character range and its overlay.
Sampling applies enabled font and paint attributes to that range; Shift samples color only.
Returning to Type retains the range; deselection and document changes clear stale ranges.
Character styles cannot represent object opacity or blend modes. With Transparency enabled,
sampling refuses a non-neutral source or target object before changing art, paint defaults,
selection or history. Disable Transparency in Eyedropper Options to sample supported attributes
while preserving the target object's transparency. Whole-object sampling remains unchanged.
Regression evidence: `tests/eyedropper.rs` covers Unicode, font/paint, Undo/Redo, tool switches,
and atomic rejection of source and target opacity/blend modes; `text_range_and_brush_sampling_options_coexist`
covers upstream brush-key sampling. Scores and estimates unchanged.

## Drag artwork between document tabs (2026-10-22)

Hold a Selection-tool move over another visible document tab for 400 ms to activate it,
then release over its canvas to copy the selected artwork. The original grab point is kept
across different zoom levels and view rotations. The source preview is rolled back before
the switch; source artwork, source history and the internal clipboard are preserved. Returning
to the source tab resumes a move (Alt copies). Escape or release outside the canvas cancels.
Changing the source revision or unexpectedly changing/closing the destination cancels a stale
transfer; focus loss, touch cancellation and multitouch cancel too. Moving tabs under a stationary
pointer does not activate further tabs until the pointer moves. The close icon does not activate a tab during a drag. Overflow-menu hover activation remains outside this change.

Under Window › Arrange › Tile, a Selection move released over another document's pane copies the
artwork into that document through `edit.dropSelection`, with no tab hover first. The pane becomes
the current window, the grab point lands under the pointer in that pane's own zoom and rotation, and
the source move is rolled back, including when the pointer enters the pane and the button is released
in the same frame. A release over another view of the source document (Window › New Window) moves the
artwork there with `object.move`, and Alt copies it. While the artwork is held over a pane, the cursor
shows a copy or a move. A move with Backquote held shifts only the patterns, so no document takes the
artwork: released over another pane or window, it shifts the patterns in the source document. A
release over a pane's rulers or scroll bars, or after Escape, changes
neither document. A press in another pane with no artwork carried still only makes its document
current. Page 14 of [the help page](https://help.adobe.com/archive/en_US/illustrator/cs4/illustrator_cs4_help.pdf)
describes documents arranged side by side, with items dragged from one document into another.
Evidence: the `canvas::panes` tests drive real pointer frames from the current pane into another
document's pane, back the other way, into another view, through a tab into a third document's pane,
and off a pane's art area.

The same release works for documents in floating windows (Window › Arrange › Float in Window) where
those windows are drawn inside the main window: on the web, on Wayland and with a control channel
attached. A Selection move released over the art area of another document's floating window copies
the artwork into that document, and one released over the pane the main window draws while the
current document floats copies it into the main window's document. A floating window that shows
another view of the source document takes a move, and Alt copies. The release is taken at the start
of the frame, before any canvas sees it, so a release in the first frame over a window still drops the
artwork. A release on a window's title bar, rulers or scroll bars, or after Escape, changes neither
document.

A floating window that is an OS window of its own, the default on Windows, macOS and X11, takes
artwork dragged from the main window or from another document's OS window, and artwork dragged out
of it lands in the main window's document or another OS window's. Only the window the button was
pressed in receives the pointer, so its position is converted through the desktop place and pixel
density of both windows. The rules are the ones above: another document gets a copy, another view of
the same document gets a move or, with Alt, a copy, and the document that takes the artwork gains one
undo step and becomes the current one, its window with the keyboard. The frontmost window under the
pointer takes the artwork: a document, panel or tab in a window behind another one there takes
nothing, and neither does a window that was minimized or closed during the drag. The source then
keeps its artwork where it was, as it does after Escape or a release between the windows. The app
takes the window that had the keyboard last for the frontmost one, so with a window manager that does
not raise a clicked window, a window that looks to be in front can take nothing where it overlaps the
source's. An OS window takes the artwork once it has drawn a frame with the pointer over it; a
release before that changes nothing. Dragging between separate windows is VectorCraft's own behavior.
Wayland tells an app neither where its windows are nor where the pointer is outside them, so
documents float inside the main window there.
Evidence: the `doc_windows` tests drive real pointer frames from the main window's canvas into a
floating window (rotated and zoomed, and in the frame the pointer arrives), from a floating window
into the main window's pane, into a floating view of the same document, and onto a title bar and
after Escape. `doc_windows/os_drag_tests.rs` does the same between OS windows, in both directions and
from one to another, on displays of different density, by a rest on a tab of the main window,
over a window that covers those tabs, and over a covered, minimized or closed window.
The cited regressions assert the internal clipboard; they do not exercise the native
system-clipboard adapter. Tab activation resets the Selection tool through
`Session::set_active`; gesture regressions verify it is idle after switching, dropping
and cancelling a transfer.

`edit.dropSelection {sourceDocument, ids, grab, at}` uses document-scoped ids
(`sourceDocument` is `document.inspect`’s session-unique `uid`), validates 1–10000 ids
before editing, targets the current editable insertion context (Paste Remembers Layers does
not reroute a drag into a matching source layer), and uses the existing
lossless paste resource pipeline: groups, editable paths/type, images, symbols and patterns
travel together. A compound path's member dragged without the others arrives as an ordinary path,
and all its members arrive as the compound path unless a compound path is isolated in the source document,
in which case the members arrive as separate paths, just as with Copy.
Same-name conflicting swatches are added under unique names to preserve
source colours; pattern fills/strokes translate with the dropped artwork to preserve their alignment. The target receives one Undo/Redo step. Invalid or closed sources fail before
editing. Existing artwork-to-panel drags retain their original behavior.

Evidence: `tests_document_drag` drives actual tab-strip/canvas pointer frames; `tests_clipboard`
covers resource rendering, id collisions, swatch conflicts, grab-point placement, locked-target
refusal, excessive ids, malformed numeric parameters and atomic invalid-input refusal. A private Linux/Xvfb native build also placed an original logo group
onto a flyer through the command API; its screenshot was inspected, source preservation and
Undo/Redo checked. Physical mouse hover on the desktop is not covered by that native smoke test.
Public behavior reference: [Illustrator public duplication documentation](https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/duplicate-objects.html).
The tab-hover workflow follows the contributor’s requested behavior. All test artwork is original geometry/text generated locally.
The new command and validation messages are translated in all 24 language catalogs, including Turkish.
Scores and hour estimates are unchanged.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-02 | patch | Fonts (#10567): the Trunk hook `cargo xtask web-fonts` also publishes the interface's `startup` and `demand` faces under `fonts/ui/`, where `SERVED_FONTS` points; before, the site lacked them and the web interface drew those scripts as missing-glyph boxes. |
| 2026-11-24 | minor | Fonts: the interface font stack is the framework's, set up by `ui_fonts()` and installed by `embed::install` (craft-fonts faces, the web's served faces, embedders); `theme::install_fonts` is gone and `interface-fonts` changes nothing. |
| 2026-11-12 | minor | Tests (#6860): compare preset refusal roots after canonicalization and Windows display normalization; canonicalize the script fixture base before constructing `MAIN`. This keeps macOS `/var` → `/private/var` aliases from masking the case-sensitivity checks; no production-code change. |
| 2026-11-12 | minor | Compile the clipboard failure helper only for Linux/BSD worker callers and unit tests; keep production macOS free of the unused helper without suppressing workspace dead-code warnings. |
| 2026-11-06 | minor | Localisation: Hindi catalog, zero/one plurals, desktop and web font requirements; AI/MT draft, native review pending. |
| 2026-10-31 | minor | Files opened while the app runs open in its window on Windows and Linux (#4892); `--new-instance` opts out. |
| 2026-10-29 | minor | Linux clipboard: core Wayland protocol text fallback where arboard has neither data-control nor X11 (the Flatpak on GNOME).; its reads wait 2 s at most. |
| 2026-10-29 | minor | Linux clipboard: a clipboard arboard can't open is retried after 1 s doubling to 60 s and logged once, instead of every 250 ms. |
| 2026-10-28 | minor | Localisation: Catalan (`ca`) catalog and registry entry (every `ca-*` locale); complete under the catalog tests. |
| 2026-10-25 | minor | Linux Wayland drag-and-drop note names eframe 0.37 (still on winit 0.30); behavior unchanged. |
| 2026-10-23 | minor | Tests: `cargo xtask test` (nextest, then doctests), one integration-test binary per crate and the files that keep their own, the dev profile's debug info. |
| 2026-10-21 | minor | Fonts › Leaving out the bundled fonts: vectorcraft-ui-egui's `interface-fonts` feature, and `theme::install_fonts` for an embedder that draws the panels without `VectorcraftApp::logic`. |
| 2026-10-21 | minor | M3: highlighted-text Eyedropper sampling preserves ranges and rejects unsupported source/target transparency atomically; regression-tested; scores and estimates unchanged. |
| 2026-10-21 | minor | Fonts › Leaving out the bundled fonts: vectorcraft-ui-egui's and vectorcraft-mcp's `bundled-fonts` features, and the engine declared without default features. |
| 2026-10-14 | minor | Document the `bundled-fonts` feature of vectorcraft-text and vectorcraft-engine (Fonts › Leaving out the bundled fonts). |
| 2026-10-14 | minor | Document registration of every explicitly supplied craft-fonts face after the existing script-specific prefix; empty input and web selection remain unchanged. |
| 2026-10-13 | minor | Document pinned PngSuite files, integrity checks and download budgets (#1729). |

> **Tab-drag status (2026-10-22):** updated from upstream, including the Turkish catalog and all three tab-drag translations requested in #3479; Selection-tool reset regression-checked and clipboard evidence scoped to internal state; drag lifecycle, insertion and regression contracts documented; behavior, scores and estimates unchanged.

| Date | Change | Tab-drag history |
|---|---|---|
| 2026-10-22 | minor | Verify Selection-tool reset after tab activation, drop and cancellation; narrow clipboard evidence to the tested internal clipboard and correct documentation grammar; behavior, scores and estimates unchanged. |
| 2026-10-22 | minor | Merge current main and complete the Turkish tab-drag labels and validation messages requested by the maintainer; all 24 catalogs covered; scores and estimates unchanged. |
| 2026-10-22 | minor | Tab-drag follow-up: reconcile upstream progress updates and document drag lifecycle, insertion behavior and regression contracts; behavior, scores and estimates unchanged. |
| 2026-10-22 | minor | Artwork dragged with Selection switches visible document tabs after a 400 ms hover, then copies editable artwork on canvas release; source and clipboard stay intact; scores and hours unchanged |
