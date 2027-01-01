# Production Preflight

Open **Window > Output > Production Preflight** (**Window > Production Preflight** with Window > Show All
Panels in One List on) before delivering artwork. Choose **PDF**, **Print** or
**Screen**, set the minimum image resolution, and optionally check only the active artboard.
The default minimum is 300 ppi for PDF/Print and 96 ppi for Screen. These are editable workflow
defaults, not a guarantee of suitability for a particular printer or display. Confirming another
Output preset refreshes its default threshold. Escape while highlighting another preset keeps the
current Output and Custom PPI value (#9724).

The panel checks:

- **Fonts:** unavailable font families and styles that will use a fallback or a substitute.
- **Text Overflow:** area type or type on a path whose text extends beyond its frame. A text
  finding with code `rubyOmitted` means the selected output omitted Ruby readings to keep layout bounded.
- **Linked Files:** missing files and files that changed since they were read.
- **Image Resolution:** effective resolution along both pixel axes at the image's placed size.
  Print includes the job's page transform, so enlarging the print can lower effective resolution.

The Fonts and Text Overflow checks include the type in placed files, also in those that a brush
draws and in the brushes of a placed file. A placed file that cannot be read is checked as the
preview saved in the document, which has no type.

Click a finding to select and zoom to the affected artwork. Right-click a finding or press
Shift+F10 on its focused row for **Select and Zoom** and any available repair action.
A font finding can select several objects. A finding inside a symbol, pattern, brush or opacity
mask locates its first visible canvas owner. If some artwork cannot be selected, the status bar
reports it and the panel still locates any selectable objects. **Find Font…**, **Relink…** and
**Update Link** open the existing repair workflows; the web build has no **Relink…**, because a
browser pick gives no path to link to. These actions do not apply an automatic font substitution
or change artwork just by checking it.

Results refresh after document edits, Undo/Redo, document switches and changes to the panel's
options. During an interaction the panel waits for the edit to finish. When the initial font scan
holds up the report, Preflight announces the refreshed results or the error that prevented them.
External files are checked again every two seconds while the panel is visible; **Recheck** runs
immediately. The panel reuses the grouping of finding rows until its cached report changes (#13332).

PDF and Screen inspect visible artwork intersecting the chosen artboards. Print reuses the saved
Print settings with the chosen artboards, including which layers print and what fits on the
sheet; it also shows the existing print-preview geometry/settings warnings. Visible repeated copies are included even when the first copy falls outside the printable sheet
(#12146). Artboard background fills count as artwork for Skip Blank (#12130). By default, Preflight
uses its selected artboards in place of the saved Print artboard mode. An Ignore Artboards print job
can therefore print artwork outside the selected artboards that Preflight has not checked. Pending
PR #13546 adds an optional **Use Print Artboard Settings** scope that follows saved All, Range or
Ignore Artboards settings, including artwork outside artboards when the saved job prints it. It also
includes the existing Print preview bitmap-resolution warning for either Print scope. Locked
artwork is still checked because locking it does not prevent output. Hidden artwork is checked only if the
Print settings include hidden layers.

For PDF, a CMYK document that holds RGB images or RGB colors gets the warning that Save PDF shows
for it with the default settings. Output › Color conversion › No conversion writes RGB images in
RGB; to write them in CMYK, choose Convert to destination with a CMYK destination, or a PDF/X-1a
preset. The warning uses the same linked image contents as PDF export. Preflight rechecks linked
images shown as saved previews.

## Coverage limits

This is a check of the document and selected output context, not validation or certification of
an exported file. The CMYK PDF warning described above covers default PDF export settings. Validation
of a selected PDF preset's full output, ink coverage, bleed adequacy and accessibility compliance remains outside these checks.

Resolution inside symbols, patterns, brushes, opacity masks and placed documents is reported as
**Not checked**, because the resource's local transform alone does not establish its final output
resolution. A resolution check with both findings and unchecked art shows **Needs attention**
and also states that some art was not checked. A vector placed document has no single bitmap PPI.

The font and text checks share the existing output-aware walk, including its bounds/clipping
approximations for generated art and container effects. Resource findings identify a representative
visible owner, not an exhaustive list of every instance. A passed check means only that no problem
of that kind was found within the stated coverage.

The same read-only report is available through `document.preflight`; see [MCP](mcp.md#production-preflight).

## Validation (2026-11-18)

Checked on Windows with Rust 1.99.1, based on `main` at `36b5a5920c`:

- Engine integration tests: 9 passed (`cargo test -p vectorcraft-engine --test preflight`).
- Panel tests: 5 passed (`cargo test -p vectorcraft-ui-egui --lib preflight`), including pointer
  selection/zoom, edits and Undo, document switching, external-file polling and explicit Recheck.
- Both test commands used `--offline --target-dir target --config profile.test.opt-level=0`.
- Existing Print Preview and Links panel engine regressions: 16 + 16 passed, run from the native
  engine test binary with filters `tests::printpreview` and `tests::linkspanel`.
- The ignored `preflight_panel_preview` test was run explicitly, rendered through the offscreen GPU
  harness and visually inspected. Its output remains under the ignored `target/` directory.
- Native Clippy for the engine and UI, all targets, passed with `-D warnings` (explicit
  `--target x86_64-pc-windows-msvc`, using `target/wasm-check` for the validation artifacts).
- Engine/UI WebAssembly typecheck passed. Formatting, asset attribution, branding, dependency
  layering and PDF dependency checks passed.
- Windows desktop build passed (`cargo build -p vectorcraft --offline --target-dir target
  --config profile.dev.opt-level=0`). The running panel was visually inspected with a sample
  exercising all four findings, and the contributor tried it in the desktop app.

`cargo xtask ci` was attempted with `CARGO_BUILD_TARGET=x86_64-pc-windows-msvc`: formatting and
workspace Clippy (all targets, `-D warnings`) passed. It was stopped during workspace-test
compilation after the separate `ui-commands --check` confirmed pre-existing drift between the
unchanged `menus/ui_commands.rs` and generated `mcp/src/ui_catalog.rs`. The complete workspace
test suite and remaining CI stages were not completed. An additional
WebAssembly Clippy run also encounters existing target-specific lints in unchanged `cmd/plugin.rs`
(`drop_non_drop`) and `font_menu.rs` (`unnecessary_lazy_evaluations`); the WebAssembly typecheck and
the native Clippy run above pass without source changes for those findings.

The engine preflight tests now live in the `it` test binary. Run them with
`cargo test -p vectorcraft-engine --test it preflight::`.

### Review follow-up on `main` at `ee60c51fd`

The exact-threshold and locked-artboard regressions were first run against the original
implementation and failed. After the fixes and merge-conflict resolution:

- All 10 engine preflight tests and 7 panel tests passed. The optional GPU preview also passed
  and was visually inspected.
- The boundary regression checks several exact PPI thresholds and a real shortfall on one axis.
- Navigation regressions cover a locked artboard, retry after unlocking, and partial selection
  that still zooms to the selectable artwork. Finding navigation never unlocks artwork.
- Formatting, native workspace Clippy with warnings denied, engine/UI WebAssembly typecheck,
  layering and PDF dependency checks passed. The complete workspace CI suite remains incomplete; the unchanged UI command catalog
  still fails its separate drift check.

## Revision history

| Date | Change |
|---|---|
| 2026-11-18 | Review follow-up: tolerate PPI rounding at the minimum, report incomplete finding selection, and retain main's symbol lookup improvements when resolving merge conflicts. |
| 2026-11-18 | Initial Production Preflight panel and command. |
