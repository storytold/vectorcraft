# Hardware parity

> **Last reviewed:** 2026-10-10 · **Last updated:** 2026-11-09 · **Change:** minor (interim macOS cursor delivery, #2292; native validation pending; scores and estimates unchanged; Windows: the pen's tilt and barrel rotation from Windows Ink, #372) · **Target:** Adobe Illustrator 2026 (30.x)

What hardware Illustrator uses, per platform, against VectorCraft. Illustrator's side is from its public
documentation (GPU Performance, touch workspace, pen pressure pages); ours from the code
(`crates/ui-egui/src/canvas.rs`, `touch.rs`, `graphics.rs`, `crates/render`). Part of
[target-app-parity.md](target-app-parity.md).

## Summary

**~35% (estimated), 25–45 h.** VectorCraft rasterizes the canvas on the CPU (multithreaded `vello_cpu`) and uses
the GPU only to composite, so any GPU that can show a window works, at the cost of GPU-accelerated preview
on huge documents. VectorCraft reads pen pressure on Windows, on the web, on macOS, and on Linux under X11, XWayland and
native Wayland, and it reads the pen's eraser end on Windows, on macOS, on Linux under X11, XWayland and native Wayland,
and on the web when it presses. It reads the pen's tilt and barrel rotation on Windows (#372), on macOS
and on Linux under X11, XWayland and native Wayland. The web build reads tilt and barrel rotation through Pointer Events. On native Wayland it reads the pen through the compositor's tablet
v2 protocol (`tablet-unstable-v2`) when a pen is attached as the app starts and the compositor offers the protocol; its
floating panels, document windows and dialogs are drawn inside the main window after the first pen motion or button event over the main window.
Until then, the pen cannot reach a native floating panel. A reader that fails to start leaves the existing window policy unchanged. The pen does not reach
window decorations that the windowing library draws; the mouse still does. At a display scale of 1, where a tool's own
pointer is a cursor image, the pen shows a crosshair in its place.

## Current implementation notes (2026-12-22 UTC)

macOS pressure, tilt and barrel rotation input use AppKit. Physical-device validation remains
outstanding. Art brush width, Pattern brush scale and Bristle brush marks use the reported pen pose
as supported by each brush, in addition to the Calligraphic and Scatter variations. The status table
remains an estimated assessment.

The airbrush finger wheel is received through AppKit on macOS, Wintab alongside Windows Ink on
Windows, the supported Linux tablet input path, and Pointer Events in the browser when the device
reports tangential pressure. Web tilt, bearing and barrel rotation depend on the pen and browser reporting those angles. Physical-device verification remains outstanding.

On Windows, a pen whose tablet driver has Windows Ink turned off is read through the driver's Wintab interface:
pressure, tilt, barrel rotation, airbrush wheel and eraser end, while the active tool takes something from the pen. The
Windows 7 build does not read that interface. It is not yet tried with a pen.

Two renderer proposals are open at this date. #2993 proposes an opt-in native GPU canvas with
CPU fallback. #9925 proposes a persisted desktop Graphics Backend preference. The current hardware
score excludes both proposals.

| Feature | Illustrator | VectorCraft macOS | Windows | Linux | Web | Status / hours |
|---|---|---|---|---|---|---|
| GPU-accelerated canvas (GPU Performance, GPU Preview, GPU anti-aliasing) | Metal, DirectX | CPU raster, GPU composite (wgpu/Metal) | CPU raster, GPU composite (DX12, OpenGL fallback) | CPU raster, GPU composite (Vulkan/GL) | CPU raster, GPU composite (WebGPU, WebGL2 fallback) | partial; a GPU renderer spike is pending (M5): 15–25 h |
| Multithreaded rendering off the UI thread | partial | yes | yes | yes | single-threaded | beyond Illustrator |
| Hybrid-graphics GPU choice | automatic | power-saving GPU by default, Preferences › Graphics Processor | same; DX12 then OpenGL; no Vulkan unless asked (#545, #806) | the desktop's GPU | browser | done |
| Restart on another GPU when the first fails to present | — | yes (#502, #964) | yes | yes | restart on lost device (#369) | done |
| Pen pressure | yes (Wacom, Windows Ink, macOS tablet events) | yes, read from AppKit's tablet events before the window gets them (winit reports none), each move of a stroke with its own pressure, mouse event coalescing off (#852; not yet tried on a Mac) | yes: with Windows Ink from the pen's pointer messages, and with it turned off from the tablet driver's Wintab interface (part of #1990; not yet tried with a pen) | under X11 and XWayland (Preferences › User Interface › Linux Display Server, #1151, #2028; Automatic uses XWayland when a pen is attached on a Wayland session, #4967), read from XInput2 raw events (#764); on native Wayland, read from the compositor's tablet v2 protocol on the window's own connection, which also gives the pen's moves and presses (without the protocol, pointer emulation remains the compositor’s responsibility, #491) | browser pointer events, with coalesced events; Apple Pencil on iPad (hover, palm rejection: fingers navigate after a pen contact until reload) | partial: a check with a pen on a Mac and on a native Wayland desktop |
| Pen tilt, bearing, barrel rotation (6D Art Pen) | yes, drives brushes | read from AppKit's tablet events (tilt, and the barrel rotation of a pen that reports one); Calligraphic and Scatter brushes vary with them (#764; physical-device verification outstanding) | with Windows Ink, read from the pen's `POINTER_PEN_INFO` (tilt and barrel rotation where its pen mask says the pen reports them), and with it turned off from the driver's Wintab interface; Calligraphic and Scatter brushes vary with them (#372; not yet tried with a pen) | under X11 and XWayland, read from XInput2 raw events, and on native Wayland from the compositor's tablet v2 protocol; Calligraphic and Scatter brushes vary with them (#764) | reads the reported tilt axes and barrel twist through Pointer Events | partial: physical-device verification remains outstanding. Art brush width, Pattern brush scale and Bristle brushes use supported pen pose (#8490) |
| Pen eraser end | yes | the eraser end (AppKit's tablet proximity events) selects the Eraser tool and the tip brings back the tool used before, as on Linux (#852; not yet tried on a Mac) | with Windows Ink, an inverted pen or its eraser button (`PEN_FLAG_INVERTED`, `PEN_FLAG_ERASER` in the pen's pointer messages) selects the Eraser tool and the tip brings back the tool used before, as on Linux; with it turned off, the driver's Wintab interface reports the end while the active tool takes something from the pen (not yet tried with a pen) | under X11, XWayland and native Wayland (the tablet v2 protocol's eraser tool), the eraser end selects the Eraser tool and the tip brings back the tool used before (#764) | a press of the eraser end (Pointer Events eraser button, `button` 5) selects the Eraser tool, and that press erases; a press of the tip brings back the tool used before; Pointer Events report no end while the pen hovers | partial |
| Touch gestures (pinch zoom, two-finger pan, rotate view, Touch workspace) | yes (Windows touch, Surface) | trackpad pinch, scroll and rotate | pinch, pan (a second finger cancels the first finger's tool press, #4198); two-finger tap undo, three-finger redo (#585); in the Touch workspace a two-finger tap switches between the Selection tool and the last drawing tool, and a Document Bar holds the artboard and zoom controls in larger targets; a long press opens the context menu, or the Context widget on an object in the Touch workspace | same where winit reports touch | eframe until the first pen contact, then Pointer Events (pen and fingers told apart); long press as on Windows | partial: touch-screen rotation missing (the Touch workspace ships, #3139), 3–5 h |
| Trackpad (smooth scroll, pinch) | yes | yes | precision touchpads | smooth scroll; pinch and rotate on native Wayland where the compositor offers pointer gestures (#5981), not under X11 or XWayland | yes | done |
| HiDPI / Retina, per-monitor scale | yes | yes | yes | yes | yes | done; a window dragged between monitors of different scale can still grow on Windows (#1459, open); the custom title bar's window on Windows stays truly borderless when drawn through OpenGL so the pointer lines up with what is drawn (#1791, #1758; awaiting the reporter's confirmation), and keeps its caption styles when drawn through Direct3D or Vulkan so the desktop animates it (#11286) ; macOS cursors use aligned 1×/2× native image representations (#2292), covered by headless construction tests; mixed-display transitions and physical cursor sizing remain unverified, no additional hardware validated |
| Multiple monitors: panels and document windows on another screen | yes | yes: floating panels (#4135) and floating document windows (#5278) are OS windows, and a floating panel reopens on the monitor where it was left (#6038) | yes | under X11; on Wayland they are windows inside the main window | — | partial: Wayland remains, 6–10 h (with multiple windows, gap G7) |
| Display colour profile (proof and display through the monitor's ICC) | yes | yes: the window is tagged sRGB and macOS converts it | yes: the display's default ICC profile, Windows' own conversion with Advanced Color on | X11: colord or `_ICC_PROFILE`; Wayland: sRGB | — | done on macOS, Windows and X11; Wayland and floating document windows remain |
| 3D GPU rendering (Materials, ray tracing) | yes | — | — | — | — | missing: 3D and Materials draw on the CPU, shaded or wireframe, with no ray tracing (#1453; gap G3) |

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-11-09 | minor | Interim macOS canvas cursor delivery (#2292): existing artwork in aligned 1×/2× AppKit representations, visible system fallback and host-owned restoration. Headless routing, bitmap and ownership coverage; native timing, menus, focus/handback, mixed displays, Spotlight and full-screen Spaces remain unverified. Scores and estimates unchanged. |
| 2026-11-05 | minor | Windows (#372): with Windows Ink, each pen pointer message's `POINTER_PEN_INFO` gives the pen's tilt (`tiltX`, `tiltY`) and barrel rotation where its pen mask says the pen reports them, written into the canvas's pen feed as on macOS and Linux, so a 6D Art Pen's barrel turns a Calligraphic brush's nib. Unit-tested (`windows_stylus::tests::a_pens_tilt_and_rotation_come_where_it_reports_them`); not yet tried with a pen, so the score is unchanged (estimated) |
| 2026-11-01 | patch | Linux (#4967): on a Wayland session, Linux Display Server › Automatic opens the window through XWayland when a pen is attached as the app starts, as X11 (XWayland) When a Pen Is Attached does and as PhotoCraft does; on native Wayland winit 0.30 gets no tablet input and KWin 6.3+ and Mutter emulate no pointer, so the pen moved only the compositor's cursor. `VECTORCRAFT_NATIVE_WAYLAND=1` keeps Wayland unless Linux Display Server is set to X11. Unit-tested (`xwayland::tests`); not tried with a tablet; score unchanged (estimated) |
| 2026-10-30 | patch | Touch (#4198): a second finger landing cancels the tool press the first finger began, also in the same frame (the Pencil's stroke and a Selection move are rolled back, nothing enters the undo history), and a finger landing while another is down presses nothing, so a pinch or two-finger pan only navigates. Headless canvas test `a_second_finger_cancels_the_tool_gesture_the_first_began`; not tried on a touch screen; score unchanged (estimated) |
| 2026-10-24 | minor | macOS: an AppKit local event monitor reads each mouse and tablet event's pen pressure and the pen's end before the window gets it and writes them into the canvas's pen feed (#852): each pointer move of a stroke keeps its own pressure, mouse event coalescing is off, and the eraser end selects the Eraser tool. The mapping is unit-tested on every platform and the macOS code type-checks for `aarch64-apple-darwin`; not yet tried on a Mac with a tablet, so the score is unchanged (estimated) |
| 2026-10-15 | patch | Web review: preserve pen buttons and modifiers; leave fingers to eframe before the first pen contact; remove persistent pen policy. Canvas regression tests cover intermediate moves and long-touch cancellation on native and web input. Physical-device QA pending. |
| 2026-10-14 | minor | Tool cursors are painted into the window on Wayland (#1652; not run on Linux, #1645 stays open until confirmed); On Windows the custom title bar's window stays truly borderless, so the pointer lines up with what is drawn on systems where the hidden caption offset it (#1791, #1758; awaiting the reporter's confirmation); neither is confirmed on the hardware that reported it, so nothing is marked done |
| 2026-10-13 | minor | Web: the shell reads pen and finger Pointer Events itself (pen pressure with coalesced events, Apple Pencil hover, palm rejection: after a pen contact fingers only navigate until reload; long press opens the context menu); score unchanged (estimated) |
| 2026-10-13 | minor | A window whose surface is larger than 8192 px (stretched over several monitors, or grown by a drag between monitors of different scale) is configured up to the graphics adapter's limit instead of closing the app (#1495, part of #1459); the window growing during that drag on Windows is still open; not reproduced on a mixed-scale setup |
| 2026-10-11 | minor | Preferences › Performance › Linux Display Server › X11 (XWayland) opens the window through XWayland on a Wayland session, where pens and dropped files reach the app (#1151); score unchanged (estimated) |
| 2026-10-10 | major | First checklist from the canvas, touch and graphics code and the open hardware issues |
