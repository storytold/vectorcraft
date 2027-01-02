# Releasing VectorCraft

> **Last updated:** 2026-10-12 · **Change:** minor (RPM runtime capabilities and metadata checks, #1275)

Every push to the `release` branch runs `.github/workflows/release.yml`. The workflow builds
installers for macOS, Windows, Linux (including Flatpak bundles and RISC-V packages) and FreeBSD, plus the web build, and creates or updates a
**draft** GitHub Release named `VectorCraft v<version>`. Nobody sees a draft until a maintainer
publishes it.

User-facing names say **VectorCraft**. Files, binaries and ids stay lowercase
(`vectorcraft-<version>-<platform>-<arch>.<ext>`, `ai.storyteller.vectorcraft`).

## The version of `main`

`main` has the version of the next release with `-dev`: `0.4.0-dev` after 0.3.0 or 0.3.2 is published.
`cargo xtask version` prints it. It lives in exactly one place, `[workspace.package] version` in the
root `Cargo.toml`; every crate inherits it and the packaging scripts read it from there.

Only a build that somebody makes on their own computer uses the version of `main`. The Release workflow
works out a release's version from the published releases (*Version of the release* job), and the nightly
builds take theirs from the newest published release.

When a release that is not a pre-release is published, the Release workflow's *Raise the version of
main* job opens a pull request that sets the next version. The nightly run on `main` does the same when
`main` is still behind. A patch release of an older version leaves `main` as it is.

- There is one such pull request, from the branch `version/next`. The job updates it when a newer
  version is due, when `Cargo.lock` changed on `main`, or when it conflicts with `main`, and replaces
  what is on that branch.
- A pull request that a workflow opens does not start CI. Close it and open it again to start CI.
- When GitHub does not let the job open the pull request, the job's summary has a warning with the
  command to run by hand, and the run does not fail. Workflows can open pull requests only where
  *Settings › Actions › General › Allow GitHub Actions to create and approve pull requests* is on.

To set the version by hand, write the tags of the published releases to a file and run `set next`:

```sh
mkdir -p target
gh release list --repo storytold/vectorcraft --limit 1000 --exclude-drafts --exclude-pre-releases \
  --json tagName --jq '.[].tagName' > target/releases
cargo xtask version next target/releases       # prints the next version
cargo xtask version set next target/releases   # sets it, unless main has it or a higher one
```

The nightly run also warns in the summary of the *What's New entries* job while the version of `main`
is not higher than the newest release (`cargo xtask version check target/releases`).

## Cutting a release

Nobody chooses the number of an ordinary release. It is the minor version after the newest published
release that is not a pre-release: 0.4.0 after 0.3.0 or 0.3.2. The examples are for that release.

1. **Update What's New** on `main`. In
   `crates/ui-egui/src/whats_new/features.rs`, set `RELEASE` to the release the entries are for
   (`0.4` for 0.4.0 and its release candidates; the check below names it), remove the last release's entries and their pictures in `assets/whats-new/`,
   and add the main new features. The comment at the top of the file says what an entry needs. Then run the check:

   ```sh
   cargo xtask whats-new
   ```

   It fails when the list is for another release or has no entries, and when an entry is left from an
   earlier release or has no picture. The Release workflow runs it before it builds anything, with the
   version it builds, and stops there when it fails. The command here goes by the version of `main`, so
   merge the pull request that raises it after a release first. The nightly dry run on `main` only warns. The job's
   summary lists the merged pull requests with the `enhancement` label since the last published release
   that no entry names in its `// Pull requests:` comment. Until the
   list is updated, the one on `main` can be for a release before the `-dev` version;
   `cargo xtask whats-new --dry-run` checks it that way.
2. **Merge `main` into `release`** and push. The merge commit's message says what changed for users. The
   version in `Cargo.toml` stays the one of `main`, with its `-dev`. The workflow starts by itself.

   After a release candidate or a patch release, the `release` branch has a version without `-dev`. The
   merge then conflicts in the version, or keeps the one of the `release` branch without a conflict. Put
   the `version` line of `main` in `Cargo.toml` before you commit the merge, and bring the lock file up to
   date:

   ```sh
   git checkout main -- Cargo.lock
   cargo update --workspace
   ```

3. **Wait for the draft.** When every job is done (macOS notarization is the slow part), the
   Releases page has a draft `VectorCraft v0.4.0`, with every
   artifact and `SHA256SUMS.txt`. The notes are generated from the merged pull requests. The first job's
   summary has the version.
4. **Check it.** Download an installer or two, check their signatures, and read the job summaries.
   [Secrets](#secrets) lists what a missing signing secret does on each platform.
5. **Publish** the draft in the GitHub UI. Publishing creates the `v0.4.0` tag. After that a pull
   request raises `main` to the next version.

Pushing to `release` again before you publish rebuilds the same draft and replaces its assets.

**The tag's source.** The tag `v0.4.0` is on a commit that the workflow makes on top of the pushed
one. That commit sets the version to 0.4.0 in `Cargo.toml` and `Cargo.lock` and changes nothing else, so
a package built from the tag has the release's version. The commit is not on the `release` branch.
Until the draft is published, a branch whose name starts with `version/v0.4.0-` keeps it; the workflow
deletes that branch after the release is published. The programs show the pushed commit
as their build commit.

### A patch release or a release candidate

A person chooses the number of a patch release or a release candidate, and of a new major version. The
workflow uses a version without `-dev` on the `release` branch as it is, and the tag is on the pushed
commit.

1. Bring the fixes to the `release` branch. For a release candidate or a major version, merge `main`
   as above.
2. Set the version there, commit `Cargo.toml` and `Cargo.lock` as `Release: VectorCraft v0.3.1`, and push:

   ```sh
   cargo xtask version set 0.3.1     # or 0.4.0-rc.1
   ```

   The command prints a reminder when What's New is for another release. A patch release keeps the list.
3. Wait for the draft, check it and publish it, as above. A version with a pre-release suffix (`-rc.1`)
   is marked as a pre-release.

Do not merge the version of the `release` branch back into `main`.

When the version is already published, the workflow stops before it builds anything and says what to do.

### A version by hand

*Actions › Release › Run workflow* runs the whole pipeline by hand. The optional
`version` input (such as `0.4.0-rc.1`) is the version of that run, whatever `Cargo.toml` has. It cannot be a
`-dev` version. Without the input, the version is worked out as for a push. Each build job
applies the version with `cargo xtask version set` before building.
Pick the `release` branch: on any other
branch the build fails before it starts. With the `flatpak-oci-tag` input, the run builds nothing and
only publishes that release's Flatpaks. The scheduled run of the Release workflow on `main` is a dry
run: it builds everything except macOS, signs nothing and creates no draft release.

Flatpak permission repairs need one update through the existing host-side installation method.
After that update, Help > Check for Updates can inspect and update standalone bundles.
Repository-managed installations continue to use their package manager; launcher-pinned
versions keep their selected version. Both Flatpak manifests must grant network access,
the host Flatpak interface, and read-only access to the shared version choices.

## What gets built

| Platform | Artifacts | Built on |
|---|---|---|
| macOS 11+ (Apple silicon, Intel, and universal) | `vectorcraft-<v>-macos-<arch>.dmg`, `vectorcraft-cli-<v>-macos-<arch>.zip` | `macos-15` |
| Windows x64 | `vectorcraft-<v>-windows-x64.msi`, `vectorcraft-<v>-windows-x64-portable.zip` | `windows-latest` |
| Windows on ARM64 | `vectorcraft-<v>-windows-arm64.msi`, `vectorcraft-<v>-windows-arm64-portable.zip` | `windows-11-arm` |
| Linux x86_64 | `vectorcraft-<v>-linux-x86_64.{AppImage,deb,rpm,tar.gz}` | `ubuntu-22.04` |
| Linux aarch64 | `vectorcraft-<v>-linux-aarch64.{AppImage,deb,rpm,tar.gz}` | `ubuntu-22.04-arm` |
| Linux riscv64 | `vectorcraft-<v>-linux-riscv64.{deb,rpm,tar.gz}` (cross-compiled, glibc >= 2.39; CLI smoke-tested under QEMU) | `ubuntu-24.04` |
| Linux AppImage updates | `vectorcraft-<v>-linux-{x86_64,aarch64}.AppImage.zsync` | with the AppImages |
| Flatpak x86_64, aarch64 | `vectorcraft-<v>-linux-{x86_64,aarch64}.flatpak` | `ubuntu-24.04`, `ubuntu-24.04-arm` (repackages the Linux tarball) |
| Arch Linux x86_64, aarch64 | `vectorcraft-<v>-linux-{x86_64,aarch64}.pkg.tar.zst` | `ubuntu-24.04` (repackages the Linux tarball) |
| FreeBSD 15.1+ x86_64, aarch64 | `vectorcraft-<v>-freebsd-{x86_64,aarch64}.{pkg,tar.gz}` | a FreeBSD 15.1 VM on `ubuntu-latest` |
| Web | `vectorcraft-web-<v>.zip`, a static site (see [`packaging/web/README.md`](../packaging/web/README.md)) | `ubuntu-latest` |

For macOS, `<arch>` is `aarch64` for Apple silicon, `x86_64` for Intel, or `universal` during the transition.

In a stable build, `vectorcraft --version` and `vectorcraft-cli --version` print the version from
`Cargo.toml`. In a Nightly build both print the Nightly's own version
([Nightly release preparation](nightly-release-preparation.md)).

**Fonts.** Every build job checks out [craft-fonts](https://github.com/storytold/craft-fonts) at a
pinned commit (the `ref:` of its craft-fonts checkout step) and builds with `CRAFT_FONTS_DIR` and
`CRAFT_FONTS_REQUIRED=1`, so a release fails if its craft-fonts fonts are unavailable. Stable desktop
packages install those faces, and the `assets/fonts` faces other than Source Sans 3 Regular, in the
`fonts` folder that the programs read at run time. Each packaging script runs
`cargo xtask font-folder` with the packaged programs. The command writes the folder, and fails
before writing it if any of the programs was built for a different folder. Nightly builds compile
every face into the program (`VECTORCRAFT_EMBED_FONTS=1`). The web build
embeds the `assets/fonts` faces, the UI font BIZ UDPGothic Regular and a few characters of Noto Sans
CJK SC for the language names. The site
serves the faces listed in `crates/text/web-fonts.txt` from its `fonts` folder, each with its license
beside it. The packages carry the craft-fonts fonts' licenses as `OFL-<family>.txt` and the licenses
of the `assets/fonts` faces as `assets/fonts/OFL-<family>.txt`, or as `OFL-bundled-<family>.txt` beside
`NOTICE` in the flat nightly archives and the nightly macOS app. Packaging fails when a font has no license (`packaging/env.sh`,
`packaging/windows/font-licenses.ps1`). The same two files put the other license files that `NOTICE` names,
the `licenses` folder included, in each package at the paths that `NOTICE` gives. The flat nightly
archives and the nightly macOS app have their texts at the end of their copy of `NOTICE`. A new
license file goes in `licenses`; one in another folder also needs a line in the lists of both files. Bump the pins deliberately, in every job at once.
The build option is in
[`docs/development.md`](development.md) › Fonts.

### Start check

At their end, `packaging/windows/package.ps1`, `packaging/macos/package.sh` and
`packaging/linux/package.sh` run `packaging/start-check.py` on the app they packaged, when the machine
can run that architecture. They do not install the packages first. The app starts in a settings folder
of its own that holds `packaging/start-check-config.toml`, the settings VectorCraft 0.27.0 saved, and
without `VECTORCRAFT_NO_PREFS`. The check opens a document over the control channel, waits until the app has
answered for 10 more seconds, and quits it. After the document opens, each inspection can retry for
up to 30 seconds while waiting for the window to draw. The packaging fails if the app ends early,
fails to read the settings, stops answering, or quits with an error. The message names the moment
and the exit code and shows the end of the app's output. Signing secrets are not passed to the app.

- Windows: the check starts `vectorcraft.exe` from the folder in the portable zip. It needs `python`.
  If `python --version` cannot run successfully, the check is skipped, and on GitHub Actions the
  packaging fails. A start that a graphics adapter fails counts as ended, because the app then
  starts again as another process.
- macOS: the check starts the signed `VectorCraft.app`. An Intel build on an Apple silicon Mac needs Rosetta.
- Linux: the check starts the program of the deb, rpm and tar.gz, and then the AppImage in its
  extract-and-run mode, on an Xvfb display with Mesa's software OpenGL. If Xvfb or any of
  `libX11-xcb.so.1`, `libXcursor.so.1`, `libXi.so.6`, and `libxkbcommon-x11.so.0` is missing, the
  packaging fails on GitHub Actions. Elsewhere the check is skipped with a warning.
  Xvfb also runs with a filtered environment that excludes signing secrets.

A nightly build has no control channel, so the check does not run for it. The daily dry run of
`release.yml` runs it for Windows and Linux on the same branch.

After a stable release, save its settings for the next one with its program and commit the file:

```sh
python3 packaging/start-check.py <program> --save-settings packaging/start-check-config.toml
```

### Build stages

By default a packaging script compiles, links and packages in one run. With `--stage <name>`
(`-BuildStage <name>` in `package.ps1`) it runs a part of that, so several CI jobs can share one
build. `packaging/linux/package.sh`, `packaging/macos/package.sh`, `packaging/windows/package.ps1`
and the `nightly.sh` scripts take it.

| Stage | What it does |
|---|---|
| `all` | everything (the default) |
| `libraries` | compiles every crate except the programs |
| `link` | builds the programs from the compiled crates |
| `package` | packages the programs that `link` built |
| `link-package` | `link`, then `package` |

- For every stage except `all`, `CARGO_TARGET_DIR` must be an absolute path when it is set.
  The `nightly.sh` scripts require an absolute `CARGO_TARGET_DIR` in every stage.
- Every stage needs the same commit, version, build date, channel, fonts folder (`CRAFT_FONTS_DIR`)
  and target. Set `VECTORCRAFT_BUILD_DATE` when the jobs can run on different days. A stage fails
  when the stage before it has not finished in the target folder for the same values.
- Between two jobs, hand over the target folder with its file times and permissions, and Cargo's
  build folder when `build.build-dir` puts it elsewhere. The checkout and Cargo's home folder need
  the same paths and file times in both jobs.
- `link` and `link-package` fail when Cargo compiles a library crate again.
- `package` fails when a program in the target folder changed after `link` built it. The stable packages still run
  `cargo xtask font-folder`, which needs Rust.

`packaging/stage-rustc.rs` is the rustc wrapper that leaves crates out or refuses them.
`packaging/build-stage-tests.py` and `packaging/windows/build-stage-tests.ps1` run the scripts'
stages on a small workspace.

### macOS

`packaging/macos/package.sh` builds `aarch64-apple-darwin` and `x86_64-apple-darwin` with
`MACOSX_DEPLOYMENT_TARGET=11.0`, joins them with `lipo` and assembles `VectorCraft.app`:

- `Info.plist` is generated from `Info.plist.in` (bundle id `ai.storyteller.vectorcraft`,
  `LSMinimumSystemVersion` 11.0, the version and the build commit). The icon is
  `assets/app-icon/vectorcraft.icns`. `cargo xtask bundle` fills in the same template for its
  development app.
- **Document types:** `Info.plist.in` declares the extensions in the engine's `OPEN_EXTS` except those
  in `UNASSOCIATED_EXTS` (`crates/engine/src/cmd/fileio/formats.rs`), so Finder opens those files with
  VectorCraft (double-click, Open With, a drop on the Dock icon). Finder does not offer VectorCraft
  for the others, such as `.psd`, `.cdr` and `.heic`, or for text, RTF and Word files; File › Open
  still reads them. VectorCraft owns its own formats and is an alternate for the others it declares.
  A test keeps the list in step with the engine. AppKit hands the files to the app as open-document events, which
  `apps/vectorcraft/src/open_documents.rs` opens like files named on the command line.
- **AppleScript:** `scripting.sh` puts the dictionary `VectorCraft.sdef` in `Contents/Resources` and
  checks it with `xmllint` against the system's DTD. `verify.sh` checks the app in the DMG the same
  way. The Nightly bundle has no dictionary, because the ArtCraft Launcher does not accept the file.
- **Signing** goes inside-out with the hardened runtime and a secure timestamp: the executable
  first, then the bundle, with no `--deep` on the final signature. The entitlements
  (`entitlements.plist`) are deliberately empty.
- **Notarization:** the app is zipped and sent with `xcrun notarytool submit --wait`, then the
  ticket is stapled and checked with `stapler validate` and `spctl`. The app goes on a DMG
  (`hdiutil create -srcfolder`, retried when a CI runner's device is busy, with an `Applications` link
  to drag onto), which is signed, notarized and stapled too; the app mounted from it must pass
  `codesign --verify --strict --deep` (#1085). Its Finder window (background, icon size and positions) comes from
  [`packaging/macos/dmg/`](../packaging/macos/dmg/README.md), and its volume is named `VectorCraft`
  without the version, which the window's background needs; the DMG file name keeps the version.
- **CLI:** the universal `vectorcraft-cli` is signed the same way, zipped, and the zip is
  notarized. A bare executable can't hold a stapled ticket, so Gatekeeper looks the CLI's ticket up
  online the first time a downloaded copy runs.

Locally, without certificates, the script signs ad hoc (`codesign -s -`) and skips notarization,
which is enough to check the bundle and the DMG on your own Mac:

```sh
packaging/macos/package.sh --arch universal   # needs both rustup targets
packaging/macos/package.sh --arch aarch64     # quicker, host only
```

### Windows

`packaging/windows/package.ps1 -Arch x64|x86|arm64` builds with `-C target-feature=+crt-static`,
so neither the MSI nor the portable zip needs the Visual C++ redistributable. The flag is scoped
to the target triple, so host build scripts aren't affected. Releases contain the x64 and arm64
packages only; the 32-bit ones are built by hand with `-Arch x86`.

- Before packaging, the script checks each binary's PE machine type against `-Arch` (an x64 build
  can never ship labelled arm64), that `vectorcraft.exe` is a GUI program (no console window),
  that `vectorcraft-cli.exe` is a console program, that both programs reserve 8 MiB of stack for
  their first thread and that `vectorcraft_thumbnail_handler.dll` is a DLL. When the packaging process has the package's architecture, it also loads the DLL and
  checks its four COM exports.
- **Thumbnail handler:** both packages put `vectorcraft_thumbnail_handler.dll` (the Explorer
  thumbnail handler for `.vectorcraft`, `.drawcraft` and `.vctemplate` files) next to
  `vectorcraft-cli.exe`, which it runs from its own folder. The MSI writes the handler's
  registration under `Software\Classes` in the installation's scope and removes it on uninstall;
  in the portable folder, `regsvr32 vectorcraft_thumbnail_handler.dll` registers it for the
  current user. The handler makes no thumbnails while `ExplorerAppIcon` (`REG_DWORD`) in
  `HKEY_CURRENT_USER\Software\VectorCraft` is 1. The app writes that value for Preferences › File
  Handling › Show App Icon Instead of Artwork in File Explorer, and uninstalling leaves it.
- **Portable zip:** it ships `packaging/windows/portable.txt` beside `vectorcraft.exe`. That
  marker (or a `VectorCraft.portable` file) switches on portable mode, as in PhotoCraft: `config.toml`
  and the folders next to it (Swatches, Graphic Styles, Fonts, Data Recovery, logs…) go to
  `VectorCraftData\` next to the exe instead of `%APPDATA%\VectorCraft`. When `VectorCraftData`
  is created or has nothing saved in it yet, the settings already in `%APPDATA%\VectorCraft` are
  copied into it (the originals stay), so someone updating a portable zip from before the marker
  keeps their settings. Without a `config.toml` in the settings folder, the app reads the settings
  once from the `ui.json` that older versions wrote there. The log gives the number of skipped entries and the first reason. Files
  that may copy later, for example after another program closes a file or disk space is freed,
  are listed in `VectorCraftData\.settings-copy\pending.json`. Each later start on that user
  profile tries them again, and a file that the portable copy has saved itself is never replaced.
  Each file is first copied to `.settings-copy.part` in its new folder and then renamed. Where there
  is no rename that keeps an existing file (FreeBSD, some network folders; Windows always has one),
  the file gets its name as a hard link. If the system reports that hard links are unsupported,
  the file stays in the old profile and the app gives up on copying it. If the link is refused for
  another reason, the app tries again at each later start. Only one start copies at a time: it locks
  `VectorCraftData\.settings-copy.lock`, and a start that finds it locked copies nothing. That file
  stays there and says that the first copy is over, so it isn't done again when `VectorCraftData`
  has no settings left.
  If that list can't be updated, the app removes it and doesn't try those files again, so a file
  deleted from `VectorCraftData` doesn't come back. Files that don't fit in the list (4 MiB)
  aren't tried again either. The log says so in both cases.
  If `VectorCraftData` or the initial list can't be written, or the first start can't use the lock
  file, the app logs a warning and uses `%APPDATA%`. Deleting `portable.txt` returns settings to the
  user profile (the `VectorCraftData` folder is left as it is). The MSI has no marker.
  `VECTORCRAFT_CONFIG_DIR` still wins, `VECTORCRAFT_NO_PREFS` never looks for the marker, and a
  portable copy skips the one-time read of the old DrawCraft settings.
  The logic is in `apps/vectorcraft/src/profile.rs`. On the other platforms the marker goes where
  the user sees the app, never inside it: on macOS next to `VectorCraft.app` (nothing is written
  inside the signed bundle), for an AppImage next to the `.AppImage` file (`$APPIMAGE`; the mounted
  executable's own folder is read-only). Flatpak isn't supported: `/app` is read-only and the
  sandbox has no folder "beside the app", so a Flatpak install always uses its own config folder.
- `vectorcraft.wxs` (WiX) is a dual-scope package (per-user by default into
  `%LOCALAPPDATA%\Programs\ArtCraft\VectorCraft`, per-machine into `Program Files\ArtCraft\VectorCraft` (`Program Files (x86)` for the 32-bit build),
  see `packaging/windows/INSTALLATION.md`) with a plain (not advertised) Start Menu shortcut
  that shows the icon in `vectorcraft.exe`
  and an App Paths entry (Win+R `vectorcraft`). Same-version upgrades are allowed, so release
  candidates replace each other. An update keeps the shortcuts, so a taskbar pin stays, and an update
  that fails puts the old version back.
- Double-clicking the MSI opens a setup wizard (WixUI_InstallDir without the licence page; the scope page appears only for a new full-UI install, not for
  maintenance, uninstall or reduced and silent runs):
  a scope page ("Only for me" or "Everyone on this computer"), Welcome, install folder (remembered for
  upgrades in `HKLM` or `HKCU\Software\VectorCraft\InstallDir` according to scope),
  Shortcuts (a "Create a desktop shortcut" box, ticked for a first install), Ready, a progress page, and a Finish page
  that says where to find the app, with a ticked "Launch VectorCraft" box. The pages name the full
  version (`vectorcraft.en-us.wxl`). `package.ps1` draws the wizard's banner and side bitmaps from
  the app icon, so no WiX stock art ships. `msiexec /qn` still installs silently. A first
  install creates the desktop shortcut unless `INSTALLDESKTOPSHORTCUT=0` is passed;
  `INSTALLDESKTOPSHORTCUT=""` counts as not passed. An update without the property, such as the ArtCraft
  Launcher's `msiexec /passive`, keeps the desktop shortcut only if `VectorCraft.lnk` is still on the
  desktop of the install's scope (#13157). `INSTALLDESKTOPSHORTCUT=1` creates it in any case, and any
  value but `0` and `1` stops the installer. Building needs the WiX UI and Util
  extensions: `wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2`.
- Releases build the ARM64 packages on `windows-11-arm`. `.github/workflows/windows-arm64.yml`
  tests an MSI of its own, cross-compiled on an x64 runner: it installs that MSI on a Windows 11
  ARM64 runner, checks that both installed programs are ARM64, runs `vectorcraft-cli --version`
  natively and uninstalls.
- **Signing:** the shared craft-common-actions script (`actions/setup-windows-signing/sign.ps1`) signs both `.exe` files and
  `vectorcraft_thumbnail_handler.dll`, and then the `.msi`, with `signtool` (SHA-256, RFC 3161 timestamp), using whichever
  material is present:
  1. a `.pfx` certificate (`WINDOWS_CERTIFICATE`, base64, and `WINDOWS_CERTIFICATE_PASSWORD`), or
  2. Azure Trusted Signing (`AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`,
     `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_CERT_PROFILE`).

  With both, it uses the `.pfx`. Without a `.pfx` and with none or only some of the Azure values, it warns and leaves the files unsigned, so
  test builds still produce installers. With `CRAFT_ALLOW_UNSIGNED=1` the message is a notice. The script stops with an
  error when `CRAFT_ALLOW_UNSIGNED` has any other value.
  A `signtool` failure stops the packaging, and so does a protected `.pfx` without its password.
  It is the one place to adapt when the signing setup changes; `WINDOWS_TIMESTAMP_URL` and
  `SIGNTOOL` override the timestamp server and the `signtool.exe` path.

  The release and ARM64 workflows tell `package.ps1` where the script is. To sign a package that you build by hand,
  such as the 32-bit one, check out craft-common-actions and set these beside the certificate or the Azure values:

  ```powershell
  $env:CRAFT_SIGN_SCRIPT = 'C:\src\craft-common-actions\actions\setup-windows-signing\sign.ps1'
  $env:CRAFT_SIGN_PRODUCT = 'VectorCraft'
  $env:CRAFT_SIGN_URL = 'https://github.com/storytold/vectorcraft'
  ```

  `CRAFT_SIGN_PRODUCT` and `CRAFT_SIGN_URL` are the name and the address in the signature. Without `CRAFT_SIGN_SCRIPT`,
  `package.ps1` warns and leaves the files unsigned, also when signing values are set. Azure Trusted Signing needs the
  x64 `signtool.exe`, also for a 32-bit or ARM64 package: when `PATH` has another one, set `SIGNTOOL` to the Windows
  SDK's `bin\<version>\x64\signtool.exe`.

### Linux

`packaging/linux/package.sh` builds the release binaries and packages them as an AppImage, a
`.deb` and an `.rpm` (with [nfpm](https://nfpm.goreleaser.com), from `nfpm.yaml`) and a plain
`.tar.gz` tree (`bin/`, `share/`). The packages install both programs, the desktop entry, the
AppStream metainfo, the MIME type for VectorCraft documents, the icons and the licence files.

**Document types.** The desktop entry's `MimeType` lists every format File › Open reads but PSD,
PSB, `.ps` PostScript, Targa, PCX, Pixar, JPEG 2000, HEIC/HEIF, AVIF, JPEG XL, CDR, CMX, PICT, CGM,
`.pcraft`, text, RTF and Word files, so file managers list VectorCraft under Open With for them. DWG drawings and HP-GL plot
files are listed too.
`ai.storyteller.vectorcraft.mime.xml` declares the types that shared-mime-info lacks: VectorCraft
documents and templates, `.ait` templates, Affinity files (`application/x-affinity`), `.dws` and
`.dwt` DWG files (subtypes of `image/vnd.dwg`), and `.plt`, `.hgl` and `.hpg` HP-GL plot files
(`application/x-hpgl-plot`, a subtype of `application/vnd.hp-hpgl`). An `.af` file gets the
Affinity type by its content, and `.afdesign` and `.afpub` files by their extension.
A test keeps both files in step with the engine's `OPEN_EXTS` and `UNASSOCIATED_EXTS`.

The x86_64 and aarch64 jobs run on Ubuntu 22.04, the oldest GitHub-hosted image, so the binaries only need
glibc 2.35 or newer: Ubuntu 22.04+, Debian 12+, Fedora 36+ and RHEL 10. Moving the job to a newer
image raises that floor, so do it deliberately. After packaging, the job prints the `.deb`'s
metadata and contents, runs `ldd` on the binary and runs each AppImage with `--version`.

**Libraries on X11.** A window on X11 needs `libxkbcommon-x11`. The `.deb` and `.rpm` depend on it.
The AppImage and the `.tar.gz` use the system's copy, so it has to be installed there.

**RPM dependencies.** The RPMs require 64-bit shared-library
capabilities rather than distribution-specific package names: `libc` with the glibc floor, libm's
`GLIBC_2.35`, `libgcc_s`, `libxkbcommon`, `libxkbcommon-x11`, and either Vulkan or EGL. Windowing and GPU
libraries are loaded at runtime, so `ldd` alone does not list every requirement.
The glibc capabilities enforce the same floor as the `.deb`; a distribution with
an older glibc is not supported by these binaries. One names libm, whose `hypot` and `hypotf`
are the binaries' GLIBC_2.35 symbols: RHEL 9's glibc 2.34 provides `libc.so.6(GLIBC_2.35)`
through backports, so a libc capability alone let it install binaries that can't start. The
recommended windowing libraries are capabilities too. The recommended Mesa drivers and desktop portal
are package names. Recommendations do not block installation.

**Glibc floor.** The `.deb` and `.rpm` dependencies use `GLIBC_FLOOR`, which must be 2.39 on riscv64.
On x86_64 and aarch64, it accepts 2.35 (the default) or 2.39.

Before publishing a Linux release:

- [ ] Check `rpm -qp --requires` on all three architectures for the runtime capabilities
  above, including the Vulkan/EGL alternative and glibc floor.
- [ ] Install and start the package on the target RPM distributions. Synthetic
  provider tests verify metadata resolution, not a real desktop installation.

**RISC-V.** The `linux-riscv64` job cross-compiles `riscv64gc-unknown-linux-gnu` on `ubuntu-24.04`
against riscv64 libraries from ports.ubuntu.com (so the floor there is glibc 2.39) and runs
`package.sh --formats "deb rpm tar"` with `CROSS_ARCH`, `CROSS_TARGET`, `CROSS_COMPILE`,
`EMULATOR=qemu-riscv64` and `GLIBC_FLOOR=2.39` set, with `vectorcraft-cli --version` run under QEMU.

**AppImage updates.** Each AppImage embeds the update information
`gh-releases-zsync|storytold|vectorcraft|latest|vectorcraft-*-linux-<arch>.AppImage.zsync`
(appimagetool `-u`), and `package.sh` writes the matching `.zsync` beside it when `zsyncmake` (the
`zsync` package) is installed. [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate)
and AppImageLauncher then download only the changed blocks from the newest published,
non-pre-release release. The job checks both are there.

**AppImage entry point.** `packaging/linux/AppRun` is the AppImage's `AppRun` in stable and Nightly
builds. A leading `--cli` starts the bundled `usr/bin/vectorcraft-cli` with the remaining
arguments, and so does a symlink to the AppImage named `vectorcraft-cli` (the AppImage runtime
passes that name in `ARGV0`). The AppImage runtime handles its own `--appimage-*` options before
`AppRun`. Every other invocation that reaches `AppRun` starts `usr/bin/vectorcraft` with its
arguments unchanged: the GUI, or in a Nightly the launcher `nightly-launch.sh`. A Nightly CLI uses the
Nightly profile folder as `VECTORCRAFT_CONFIG_DIR` unless the caller set one, as the deb/rpm's
`vectorcraft-nightly-cli` does. When this CLI starts the GUI through the AppImage, `AppRun` clears
the profile folder override it set for the CLI. `packaging/linux/apprun-tests.py` checks
the dispatch with stand-in binaries, and `packaging/check-app-specific.sh` runs it in the
packaging-lint workflow. After a native AppImage build, `package.sh` runs
`AppRun --cli --version` and checks for the CLI's version line. Cross-compilation skips this check.

**Flatpak.** The `flatpak` jobs (x86_64 on `ubuntu-24.04`, aarch64 on `ubuntu-24.04-arm`) take the
Linux job's tarball and repackage it with `packaging/linux/flatpak-bundle.sh` and
`packaging/linux/flatpak/ai.storyteller.vectorcraft.bundle.yml` into a single-file bundle
(`flatpak install --user vectorcraft-<v>-linux-<arch>.flatpak`), then install it and run
`vectorcraft-cli --version` in the sandbox. No Rust build happens there, so the bundle carries the
same binaries as the AppImage. `packaging/linux/flatpak/ai.storyteller.vectorcraft.yml` is the
from-source manifest for a Flathub submission (its header says how to build it); packaging-lint
keeps the runtime and sandbox permissions of the two manifests identical.

### FreeBSD

The shared release workflow builds in a FreeBSD 15.1 VM on `ubuntu-latest`.
Prebuilt archives target FreeBSD 15.1 or newer, not FreeBSD 14.x. `packaging/freebsd/package.sh` writes a
`/usr/local`-style tree; users install it with
`tar -xzf vectorcraft-*-freebsd-x86_64.tar.gz --strip-components 1 -C /usr/local`. The workflow makes
the `.pkg` from that tree.

### Web

The web job builds `apps/vectorcraft-web` with trunk and zips the static site
(`packaging/web/package.sh`). [`packaging/web/README.md`](../packaging/web/README.md) covers
hosting: any path works, `.wasm` must be served as `application/wasm`, and the sample header
files for common hosts.

## The draft release

The last job waits for every build, downloads their artifacts, writes `SHA256SUMS.txt` and creates
the draft `VectorCraft v<version>` with notes generated from the merged pull requests. If the draft
already exists, it replaces its assets and keeps it a draft. If that version was published while the
workflow ran, the job fails.

After it, the job *Download sizes* (`.github/scripts/release_sizes.py`) compares each download of 1 MB or
more with the same one of two releases: the one before it, which can be a release candidate and a draft,
and the last published one that is not a pre-release. "Before" and "last" follow the version numbers, and
nightly builds are left out. The job's summary has the sizes and the growth. The job fails when a download
is normally more than 10 % (`LIMIT_PERCENT` in `release.yml`) larger than in the release before it. When the last
published release is another one, the job warns when a download is that much larger than in it. The draft
stays, and can be published when the growth is expected.

The limit is 10 % everywhere except for the 0.28.0 pre-release, which `release.yml` allows 50 %: a waiver
recorded against v0.27.0 for the shipped-code growth of that cycle (+31 % to +49.4 %), for that pre-release
only. The size job runs while the draft is built, before the pre-release flag is set at publication, so the
waiver is bound in `release.yml` to version 0.28.0 built by 2027-01-16: that build is to be published as a
pre-release only, the waiver lapses on its own after that date so a later stable 0.28.0 build is back at
10 % and needs its own size decision, and later releases get 10 %. A pre-release promoted to stable is the
same assets the waiver covered and gets no new size check. The limit and the size budget are to be revisited before 0.29.0, in follow-ups
#17340, #17341 and #17342.

Between releases, `download-sizes.yml` watches the size of `main`. Each night `release.yml` builds the installers
of `main`, without those for macOS, and makes no release. `.github/scripts/nightly_sizes.py` then compares them,
platform by platform, with the ones built for the last published release that is not a pre-release. The run fails on
the night on which the growth of a platform passes another 5 % (`LIMIT_PERCENT` in `download-sizes.yml`), and its
summary has the sizes. When GitHub no longer lists the files of that release's build, which it keeps for 90 days, the
run warns and counts the growth from the night before. `gh workflow run download-sizes.yml` repeats it for the newest
night.

## Secrets

On the `release` branch, the Release workflow's macOS, Windows, Linux, Flatpak and draft-release jobs
run in the `release` environment, which holds the signing secrets. The other jobs get no signing
secrets. The Flatpak job imports the Linux key but does not sign the bundles.

A run on `release` needs the macOS and Windows secrets:

- **macOS:** the packaging jobs fail when `KEYCHAIN_PASSWORD` or any of the five `APPLE_*` secrets is
  missing.
- **Windows:** the jobs fail before they build unless `WINDOWS_CERTIFICATE` and
  `WINDOWS_CERTIFICATE_PASSWORD` are both set, or all six `AZURE_*` secrets are.
  The shared `sign.ps1` uses the `.pfx` whenever `WINDOWS_CERTIFICATE` is set. Remove `WINDOWS_CERTIFICATE`
  when switching to Azure.
- **Linux:** without `LINUX_SIGNING_KEY` the packages and `SHA256SUMS.txt` are unsigned. The
  draft-release job shows the warning; the packaging jobs do not.

The packaging scripts accept less when you run them yourself:

| Missing | Result |
|---|---|
| `MACOS_SIGN_IDENTITY` | `package.sh` warns and signs ad hoc. It skips notarization. |
| `APPLE_CERTIFICATE` | `import-cert.sh` warns and exits successfully. With the certificate set, it prints `MACOS_SIGN_IDENTITY` and `MACOS_KEYCHAIN`; export both before you run `package.sh`. |
| `APPLE_CERTIFICATE_PASSWORD` | `import-cert.sh` tries an empty password and fails when the certificate has another one |
| `KEYCHAIN_PASSWORD` | `import-cert.sh` makes a random one |
| `APPLE_ID`, `APPLE_PASSWORD` or `APPLE_TEAM_ID` | warning; signed with the certificate, not notarized |
| `CRAFT_SIGN_SCRIPT` | `package.ps1` warns; unsigned, whichever other signing values are set |
| `CRAFT_SIGN_PRODUCT` or `CRAFT_SIGN_URL` | the shared `sign.ps1` stops with an error |
| `WINDOWS_CERTIFICATE` and any `AZURE_*` value | the shared `sign.ps1` warns, or prints a notice with `CRAFT_ALLOW_UNSIGNED=1`; unsigned |
| `WINDOWS_CERTIFICATE_PASSWORD` | the shared `sign.ps1` passes no password, and signing fails when the certificate has one |

The supervised nightly signer does not sign from `release`: it runs on `refs/heads/nightly-signer`,
which only ever fast-forwards to reviewed main commits, and the `release` environment must admit
`nightly-signer` alongside `release` before the first dispatch. Everything that can reach it is the
trust closure: all of `.github/` and `packaging/`, including `packaging/env.sh`, which
`packaging/macos/import-cert.sh` sources with the Apple keys. Stable releases still come only from
`refs/heads/release`.

| Secret | Used for |
|---|---|
| `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `KEYCHAIN_PASSWORD` | the Developer ID certificate (base64 `.p12`), imported into a temporary keychain by `packaging/macos/import-cert.sh` |
| `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID` | notarization (`APPLE_PASSWORD` is an app-specific password) |
| `WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD` | Windows signing with a `.pfx` |
| `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_CERT_PROFILE` | Windows signing with Azure Trusted Signing |
| `LINUX_SIGNING_KEY` | An OpenPGP secret key without a passphrase. It signs the Linux packages and `SHA256SUMS.txt`. Only the signed `SHA256SUMS.txt` covers the Flatpak bundles. |

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-10-14 | minor | RPM glibc floor names libm's `GLIBC_2.35`: RHEL 9's glibc 2.34 provides libc's through backports |
| 2026-10-12 | minor | RPM dependencies use 64-bit runtime capabilities and enforce glibc 2.35 (#1275); real distro install/start-up checks remain pending |
| 2026-10-12 | minor | Portable mode (#1366): the Windows portable zip ships `portable.txt`; where the marker goes on macOS and Linux, and what Flatpak can't do |

## Flatpak OCI images

The release run builds and signs the Flatpak OCI images but pushes no registry tag
(`stage-flatpak-oci: true`, storytold/craft-common-actions#536). Publishing the draft starts the
Release workflow's `flatpak-oci` job, which pushes the staged images to
`ghcr.io/storytold/vectorcraft` (`<version>-<arch>` and, for a stable version, `stable-<arch>`), so
nothing reaches Flatpak users while the release is a draft. Publish in the GitHub UI or with `gh`
as yourself: a release published with the workflow's `GITHUB_TOKEN` fires no `release` event. If
the job fails, rerun it, or run the Release workflow by hand on `release` with `flatpak-oci-tag`
set to the tag (`v1.2.3`). The staged images expire with the run's artifacts (90 days by default),
so publish before then, or push to `release` again to rebuild the draft.

## Language-data cutover checks

[VectorCraft #9387](https://github.com/storytold/vectorcraft/issues/9387) tracks
the remaining language-data cutover. The current text engine uses local English
rules and local patterns for eleven Indic language tags: as, bn, gu, hi, kn,
ml, mr, or, pa, ta and te. It already uses shared rules for bg, ru and tr,
and shared embedded patterns for de, it, pl and pt when present. Keep the
local paths until the corresponding shared rules and data preserve current
language coverage and document layout. Do not enable another language as part
of the cleanup unless that change is explicit.

For a packed test run, set CRAFT_I18N_DIR to the pinned craft-i18n checkout,
set CRAFT_I18N_REQUIRED=1, set VECTORCRAFT_EXPECT_PROOF_PATTERNS=1, and run
cargo test -p vectorcraft-text pattern_languages_break_at_their_own_patterns.
The explicit expectation makes the test fail if any of the four expected
patterns are missing. Also run the vectorcraft-text hyphenation tests in the
normal no-data build (with those variables unset) to check the fallback.

The packed workflow also checks the PDF round-trip for Swiss German (de-CH):
canvas hyphen positions and the text recovered from the PDF must agree.
The explicit packed-only test is ignored in ordinary no-data test runs.

Before a release cutover, confirm native and web builds use the intended data,
compare their compressed artifacts to builds without it, and record any
intentional break-point changes as parity exceptions. Existing release jobs
are not changed by this test.
