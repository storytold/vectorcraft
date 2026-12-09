# Quick Look extensions

Finder's thumbnails and the Space-bar preview of VectorCraft documents (`.vectorcraft`, and
`.drawcraft` from before the rename), issue #663. Two app extensions inside
`VectorCraft.app/Contents/PlugIns`, written in Rust with objc2 (no Swift or Objective-C):

| Bundle | Extension point | Principal class | What it shows |
|---|---|---|---|
| `VectorCraftThumbnail.appex` | `com.apple.quicklook.thumbnail` | `VCThumbnailProvider` (`QLThumbnailProvider`) | the PNG a save embeds, scaled to the size Finder asks for |
| `VectorCraftPreview.appex` | `com.apple.quicklook.preview` (data-based, macOS 12+) | `VCPreviewProvider` (`QLPreviewProvider`) | the embedded PNG at its saved resolution |

Both serve the type `ai.storyteller.vectorcraft.document` that `../Info.plist.in` exports.

## Files

- `crates/quicklook` (`vectorcraft-quicklook`): the read path, platform-neutral, with no `unsafe`
  (`#![forbid(unsafe_code)]`), tested and fuzzed on Linux.
- `apps/vectorcraft-ql` (`vectorcraft-ql`): the binaries `vectorcraft-ql-thumbnail` and
  `vectorcraft-ql-preview` and their Objective-C side (`src/mac/`, macOS only), which needs
  `unsafe` and allows it in that module alone, as `apps/vectorcraft` does for AppKit. On other
  systems the binaries are stubs.
- `Thumbnail-Info.plist.in`, `Preview-Info.plist.in`: the bundles' `Info.plist`, filled in (`@VERSION@`,
  `@SHORT_VERSION@`) by `../package.sh` and `cargo xtask bundle`.
- `entitlements.plist`: app extensions must be sandboxed; they read only the file Quick Look hands
  them.
- `make-test-files.sh`, `check-thumbnails.sh`: a check of the installed app's thumbnails, run on a
  Mac after installing the ad-hoc-signed app (below), with `apps/vectorcraft-ql/examples/ql_probe.rs`.
  No workflow runs them yet: CI changes go through craft-common-actions.

## Saving a file with a preview

Both providers use the PNG stored when the Preview option is enabled in the native save dialog
(or `document.save {preview: true}`). VectorCraft saves previews at up to 1024 pixels on the longer
side. The thumbnail provider scales the preview to the pixel size Finder asks for (its size in
points times the screen's scale), so it does not enlarge the preview for icons up to 512 points
on a Retina screen or 1024 points on other screens. The Space-bar preview shows a preview larger
than 256 pixels at two pixels a point, and a preview of 256 pixels or fewer, from files saved
before, at one pixel a point. Finder shows its generic icon for files without a usable embedded preview.

## Failure behaviour

A file the extensions can't show is an error for Quick Look (an `NSError` in the domain
`ai.storyteller.vectorcraft.quicklook`), and Finder shows the document icon:

| Code | Why |
|---:|---|
| 1 | the file can't be read |
| 2 | the file is larger than 512 MB |
| 3 | a newer version than this VectorCraft reads |
| 4 | the file exceeds the Quick Look JSON or preview data limits |
| 5 | not a VectorCraft document (damaged, cut short, another format) |
| 6 | no embedded preview |
| 7 | the embedded preview isn't a PNG the extension reads (at most 4096 px a side) |
| 8 | nothing to show |
| 10 | internal error caught before returning to Quick Look |

Both providers apply caps of 512 MiB on disk and 256 MiB of JSON. If the preview is stored after the
JSON, its section is capped at 256 MiB as well. These limits apply to compressed and uncompressed
files. The reader checks the native format name, version, presence of a document, and PNG without
loading the document.
The provider catches Rust panics in the read path and returns an error to Quick Look.

## Signing

`../package.sh` signs each extension (executable, then bundle) with the hardened runtime and these
entitlements before it signs the app, so `codesign --verify --strict --deep` covers them. With a
real identity, notarisation is unchanged: the app's zip and the DMG are submitted as before, and
the extensions inside are notarised with the app. Ad-hoc signing (no `MACOS_SIGN_IDENTITY`) is
enough to load them on the Mac that built them, which is what `check-thumbnails.sh` checks.

## Trying it on a Mac

```sh
cargo xtask bundle                                    # dist/VectorCraft.app, signed ad hoc
# Choose a fresh path to keep an existing VectorCraft installation intact.
APP="/Applications/VectorCraft Quick Look Test/VectorCraft.app"
ditto dist/VectorCraft.app "$APP"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP"
pluginkit -a "$APP/Contents/PlugIns/VectorCraftThumbnail.appex"
pluginkit -a "$APP/Contents/PlugIns/VectorCraftPreview.appex"
qlmanage -r && qlmanage -r cache
pluginkit -m -v -i ai.storyteller.vectorcraft.thumbnail
pluginkit -m -v -i ai.storyteller.vectorcraft.preview
cargo run --release -p vectorcraft-ql --example ql_probe -- some.vectorcraft /tmp/some.png
log show --predicate 'subsystem contains "quicklook"' --last 10m
```

`ql_probe` asks QuickLookThumbnailing for the thumbnail, as Finder does. `qlmanage` doesn't reach
these extensions on macOS 15: `qlmanage -t` gets no answer for the document type (while it does
for a PNG, and the extension answers the probe in a tenth of a second), and `qlmanage -p` can't
host a data-based preview extension (it stops on a fault in ExtensionFoundation, "no extension
context host class"). Check the Space-bar preview in Finder. `check-thumbnails.sh` runs the thumbnail checks:

```sh
packaging/macos/quicklook/make-test-files.sh target/release/vectorcraft-cli /tmp/ql-docs
cargo build --release -p vectorcraft-ql --example ql_probe
packaging/macos/quicklook/check-thumbnails.sh /tmp/ql-docs /tmp/ql-out target/release/examples/ql_probe
```

In Finder, open the fixture folder and switch between Icon View (Command–1) and Gallery View
(Command–4). The plain, compressed, legacy and 50,000-path documents should show their artwork.
The five invalid or preview-free documents should show the generic document icon. Switch between
them to check that Finder stays responsive. Quit VectorCraft, select `with-preview.vectorcraft`,
and press Space. The saved PNG should appear without launching VectorCraft. Close the preview
and double-click the same document to confirm that VectorCraft still opens it.
