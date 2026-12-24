# Finder thumbnails and previews

The two sandboxed extensions in `VectorCraft.app/Contents/PlugIns` serve thumbnails and
Space-bar previews for `.vectorcraft` and `.drawcraft` files saved with an embedded preview.
Data-based Space-bar previews need macOS 12 or later. The extensions are written in Rust, using
objc2 for the macOS APIs. They build on the providers from marr00n's #4371.

Both extensions use the same bounded reader. It reads at most 32 MiB from disk and allows up to
16 MiB for decoded JSON and 16 MiB of decoded data through a blob-backed preview. It stops after
the preview and does not load the document or continue reading unrelated saved data. It accepts
embedded PNGs up to 2048 pixels per side, with a separate PNG decode allocation limit. If the
preview is absent, unreadable or over budget, the extension returns an error and Finder shows
the document icon.

## Local regression check

Build an ad-hoc-signed bundle with `cargo xtask bundle`. To test alongside an existing
installation, copy the bundle to a fresh folder in `/Applications` and register its extensions.
Build the test probe and pass the registered app bundle to the regression script:

```sh
test_dir="$(mktemp -d "/Applications/VectorCraft Finder Check.XXXXXX")"
app="$test_dir/VectorCraft.app"
ditto dist/VectorCraft.app "$app"
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$lsregister" -f "$app"
pluginkit -a "$app/Contents/PlugIns/VectorCraftThumbnail.appex" "$app/Contents/PlugIns/VectorCraftPreview.appex"
cargo build -p vectorcraft-ql --example ql_probe
bash packaging/macos/quicklook/check-finder.sh "$app" target/debug/examples/ql_probe
```

The script checks PlugInKit before probing. Each extension identifier must have one enabled
registration, and its path must be inside `$app`. If the check reports an additional copy,
temporarily unregister that path with `pluginkit -r`, rerun the check, and restore the
registration afterward with `pluginkit -a`.

The probe expects artwork for valid native and legacy files and for a file with a large
unrelated tail. It asks for the system's best available representation for a gzip file over
budget, which must return an icon within the probe deadline. The next valid file must still
return artwork. The script makes all five documents from a drawing saved by the CLI. After
testing, unregister the extensions with `pluginkit -r`, unregister the app with
`"$lsregister" -u "$app"`, and remove the test folder.
