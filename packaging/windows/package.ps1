<#
.SYNOPSIS
  Build, sign and package VectorCraft for Windows.

.DESCRIPTION
  Produces, in $env:DIST (default: dist/release):
    vectorcraft-<version>-windows-<arch>.msi            per-machine installer (WiX v5)
    vectorcraft-<version>-windows-<arch>-portable.zip   vectorcraft.exe + vectorcraft-cli.exe +
                                                        vectorcraft_thumbnail_handler.dll + portable.txt
                                                        + fonts\

  Both packages put the fonts folder (cargo xtask font-folder) beside the executables, which read
  their fonts from it.

  vectorcraft_thumbnail_handler.dll is the Explorer thumbnail handler for .vectorcraft, .drawcraft
  and .vctemplate files. It runs vectorcraft-cli.exe from its own folder, so both packages put the
  two side by side. The MSI registers the handler in the installation's scope; in the portable
  zip, `regsvr32 vectorcraft_thumbnail_handler.dll` registers it for the current user.

  The binaries link the C runtime statically (+crt-static), so neither the MSI nor the portable
  zip needs the Visual C++ redistributable. Signing is delegated to the shared script that
  release.yml and windows-arm64.yml name in CRAFT_SIGN_SCRIPT (craft-common-actions
  setup-windows-signing); without it, or without signing secrets, the files are left unsigned
  with a warning.

  -BuildStage builds or packages a part of it (see packaging/build-stage.sh); the default does all
  of it.

  Needs: Rust (MSVC toolchain + the target), the Windows SDK (rc.exe, signtool.exe),
  and WiX v5: dotnet tool install --global wix --version 5.0.2
             wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2

.EXAMPLE
  pwsh packaging/windows/package.ps1 -Arch x64
  pwsh packaging/windows/package.ps1 -Arch x86 -SkipBuild
  pwsh packaging/windows/package.ps1 -Arch arm64     # cross-compiled; needs the MSVC ARM64 build tools
#>
param(
  [ValidateSet('x64', 'x86', 'arm64')] [string] $Arch = 'x64',
  [switch] $SkipBuild,
  [switch] $Nightly,
  [switch] $BuildOnly,
  [ValidateSet('all', 'libraries', 'link', 'package', 'link-package')] [string] $BuildStage = 'all'
)
$ErrorActionPreference = 'Stop'
if ($BuildOnly -and -not $Nightly) { throw '-BuildOnly is only for secret-free nightly compilation' }
if ($SkipBuild -and $BuildStage -ne 'all') { throw '-SkipBuild and -BuildStage cannot be used together' }
. (Join-Path $PSScriptRoot 'build-stage.ps1')
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path

function Invoke-Native([string] $What, [scriptblock] $Block) {
  Write-Output "==> $What"
  & $Block
  if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

# The version lives in one place: [workspace.package] version in the root Cargo.toml.
$Version = $env:VECTORCRAFT_VERSION
if (-not $Version) {
  $inPkg = $false
  foreach ($line in Get-Content (Join-Path $Root 'Cargo.toml')) {
    if ($line -match '^\s*\[') { $inPkg = ($line.Trim() -eq '[workspace.package]'); continue }
    if ($inPkg -and $line -match '^\s*version\s*=\s*"([^"]+)"') { $Version = $Matches[1]; break }
  }
}
if (-not $Version) { throw 'could not read [workspace.package] version from Cargo.toml' }
# MSI ProductVersion is numeric (major.minor.build); pre-release tags are dropped there.
$MsiVersion = ($Version -split '-')[0]

$Target = switch ($Arch) { 'x64' { 'x86_64-pc-windows-msvc' } 'x86' { 'i686-pc-windows-msvc' } 'arm64' { 'aarch64-pc-windows-msvc' } }
$Dist = if ($env:DIST) { $env:DIST } else { Join-Path $Root 'dist\release' }
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target' }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

# A nightly requires the prepared commit and the original run date explicitly; nightly.ps1 checks both.
if (-not $Nightly) {
  if (-not $env:VECTORCRAFT_BUILD_SHA) { $env:VECTORCRAFT_BUILD_SHA = (git -C $Root rev-parse HEAD 2>$null) }
  if (-not $env:VECTORCRAFT_BUILD_DATE) { $env:VECTORCRAFT_BUILD_DATE = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd') }
  # With VECTORCRAFT_BUILD_SHA set, local builds in this session keep the build's own font folder.
  if ($null -eq $env:VECTORCRAFT_PACKAGED) { $env:VECTORCRAFT_PACKAGED = '0' }
}

Write-Output "VectorCraft $Version for Windows $Arch ($Target)"

if ($Nightly) {
  & (Join-Path $PSScriptRoot 'nightly.ps1') -Arch $Arch -Version $Version -Target $Target -TargetDir $TargetDir -Dist $Dist -SkipBuild:$SkipBuild -BuildOnly:$BuildOnly -BuildStage $BuildStage
  return
}

if (-not $SkipBuild) {
  # A stable package is built from the stable channel, whatever the caller's environment says.
  $env:VECTORCRAFT_BUILD_CHANNEL = 'stable'
  # Static CRT: no VC++ redistributable needed. Scoped to the target so host build scripts and
  # proc-macros are unaffected.
  $flagVar = 'CARGO_TARGET_' + ($Target.ToUpper() -replace '-', '_') + '_RUSTFLAGS'
  [Environment]::SetEnvironmentVariable($flagVar, '-C target-feature=+crt-static')
  # Fail the build (rather than warn) if the icon/VERSIONINFO can't be embedded.
  $env:VECTORCRAFT_REQUIRE_WINRES = '1'
  $previousPackaged = $env:VECTORCRAFT_PACKAGED
  try {
    $env:VECTORCRAFT_PACKAGED = '1'
    $CargoArguments = '--release', '--locked', '-p', 'vectorcraft', '-p', 'vectorcraft-cli', '-p', 'vectorcraft-thumbnail-handler', '--target', $Target
    if ($BuildStage -eq 'all') {
      Invoke-Native "cargo build ($Target)" { cargo build @CargoArguments }
    } else {
      $CargoArguments += '--target-dir', $TargetDir
      $Programs = foreach ($name in 'vectorcraft.exe', 'vectorcraft-cli.exe', 'vectorcraft_thumbnail_handler.dll') { Join-Path $TargetDir "$Target\release\$name" }
      Invoke-StageBuild $BuildStage "windows-$Arch" $Root $TargetDir $Version $Programs $CargoArguments
    }
  } finally {
    $env:VECTORCRAFT_PACKAGED = $previousPackaged
  }
}
if (Test-StageEndsBeforePackaging $BuildStage) { return }

$Bin = Join-Path $TargetDir "$Target\release"

# A nightly executable can never be packaged as the stable app: its identity, its updates and its
# data folder are the nightly ones, and the MSI would install it over the stable installation.
$productName = (Get-Item -LiteralPath (Join-Path $Bin 'vectorcraft.exe')).VersionInfo.ProductName
if ($productName -eq 'VectorCraft Nightly') {
  throw 'a VectorCraft Nightly executable cannot be packaged as stable (use package.ps1 -Nightly)'
}
# No VERSIONINFO at all reads as an empty name, and an executable built without the resource
# compiler (or taken from another source with -SkipBuild) must not reach the stable MSI that way.
if ($productName -cne 'VectorCraft') {
  throw "the executable has no stable VERSIONINFO (ProductName '$productName'); rebuild with the resource compiler available"
}
foreach ($name in 'vectorcraft-cli.exe', 'vectorcraft_thumbnail_handler.dll') {
  $productName = (Get-Item -LiteralPath (Join-Path $Bin $name)).VersionInfo.ProductName
  if ($productName -cne 'VectorCraft') {
    throw "$name has no stable VERSIONINFO (ProductName '$productName'); rebuild with the resource compiler available"
  }
}

# Check both binaries' PE headers before packaging. Machine (COFF header) must match -Arch, so an
# x64 build can never ship labelled arm64. Subsystem (optional header): 2 = Windows GUI, 3 = console.
# The app must be GUI (no console window opens with it); the CLI must stay console so its output
# reaches the terminal. Both must reserve 8 MiB of stack for their first thread
# (apps/vectorcraft/windows_stack.rs): with the linker's default of 1 MiB the app can end when a
# document opens.
function Get-PeHeader([string] $Path) {
  $bytes = [System.IO.File]::ReadAllBytes($Path)
  $pe = [BitConverter]::ToInt32($bytes, 0x3C)
  # SizeOfStackReserve has 64 bits in a PE32+ file (magic 0x20B) and 32 in a PE32 one.
  $plus = [BitConverter]::ToUInt16($bytes, $pe + 0x18) -eq 0x20B
  return @{
    Machine = [BitConverter]::ToUInt16($bytes, $pe + 4)
    Characteristics = [BitConverter]::ToUInt16($bytes, $pe + 0x16)
    Subsystem = [BitConverter]::ToUInt16($bytes, $pe + 0x5C)
    StackReserve = if ($plus) { [BitConverter]::ToUInt64($bytes, $pe + 0x60) } else { [BitConverter]::ToUInt32($bytes, $pe + 0x60) }
  }
}
$Machine = switch ($Arch) { 'x64' { 0x8664 } 'x86' { 0x14C } 'arm64' { 0xAA64 } }
foreach ($check in @(@('vectorcraft.exe', 2), @('vectorcraft-cli.exe', 3))) {
  $h = Get-PeHeader (Join-Path $Bin $check[0])
  if ($h.Machine -ne $Machine) { throw "$($check[0]) is for machine 0x$('{0:X}' -f $h.Machine), expected 0x$('{0:X}' -f $Machine) ($Arch)" }
  if ($h.Subsystem -ne $check[1]) { throw "$($check[0]) has PE subsystem $($h.Subsystem), expected $($check[1])" }
  if ($h.StackReserve -ne 8MB) { throw "$($check[0]) reserves $($h.StackReserve) bytes of stack, expected $(8MB)" }
  Write-Output "ok $($check[0]): $Arch, PE subsystem $($h.Subsystem), 8 MiB of stack"
}
# The thumbnail handler is a DLL (IMAGE_FILE_DLL, 0x2000) for the same machine: Explorer loads it
# in a process of its own architecture.
$HandlerDll = 'vectorcraft_thumbnail_handler.dll'
$h = Get-PeHeader (Join-Path $Bin $HandlerDll)
if ($h.Machine -ne $Machine) { throw "$HandlerDll is for machine 0x$('{0:X}' -f $h.Machine), expected 0x$('{0:X}' -f $Machine) ($Arch)" }
if (-not ($h.Characteristics -band 0x2000)) { throw "$HandlerDll is not a DLL (PE characteristics 0x$('{0:X}' -f $h.Characteristics))" }
Write-Output "ok ${HandlerDll}: $Arch, DLL"
$Stage = Join-Path $TargetDir "windows-package\$Arch"
Remove-Item -Recurse -Force $Stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Copy-Item (Join-Path $Bin 'vectorcraft.exe'), (Join-Path $Bin 'vectorcraft-cli.exe'), (Join-Path $Bin $HandlerDll) $Stage

# The fonts both programs read from the `fonts` folder beside them, shared by the MSI and portable ZIP.
# The command checks both programs before they are signed.
$FontStage = [System.IO.Path]::GetFullPath($Stage, (Get-Location).Path)
$Fonts = Join-Path $FontStage 'fonts'
$FontPrograms = (Join-Path $FontStage 'vectorcraft.exe'), (Join-Path $FontStage 'vectorcraft-cli.exe')
Push-Location $Root
# xtask runs on the host, so it is built for the host target whatever CARGO_BUILD_TARGET or a Cargo
# configuration selects.
try {
  $HostTarget = ((& rustc -vV) | Where-Object { $_ -like 'host: *' } | Select-Object -First 1) -replace '^host: ', ''
  if (-not $HostTarget) { throw 'rustc -vV did not report the host target' }
  Invoke-Native 'cargo xtask font-folder --packaged' { cargo run -q --locked -p xtask --target $HostTarget -- font-folder --packaged $Fonts @FontPrograms }
} finally { Pop-Location }

function Invoke-Sign {
  if ($env:CRAFT_SIGN_SCRIPT) { & $env:CRAFT_SIGN_SCRIPT @args }
  else { Write-Warning "CRAFT_SIGN_SCRIPT is not set; left unsigned: $($args -join ', ')" }
}
Invoke-Sign (Join-Path $Stage 'vectorcraft.exe') (Join-Path $Stage 'vectorcraft-cli.exe') (Join-Path $Stage $HandlerDll)

# Documentation and dependency licences shared by the MSI and portable ZIP.
$Docs = Join-Path $Stage 'docs'
New-Item -ItemType Directory -Force -Path $Docs | Out-Null
foreach ($f in 'README.md', 'LICENSE', 'LICENSE-MIT', 'LICENSE-APACHE', 'NOTICE', 'ASSETS.md') {
  $p = Join-Path $Root $f
  if (Test-Path $p) { Copy-Item $p $Docs }
}
# The license files that NOTICE names, at the same paths, and the craft-fonts fonts' licenses.
. (Join-Path $PSScriptRoot 'font-licenses.ps1')
Copy-NoticeLicenses $Root $Docs
New-Item -ItemType Directory -Force -Path (Join-Path $Docs 'assets\fonts') | Out-Null
Copy-BundledFontLicenses $Root (Join-Path $Docs 'assets\fonts\OFL-')
if ($env:CRAFT_FONTS_DIR) { Copy-CraftFontLicenses (Join-Path $env:CRAFT_FONTS_DIR 'fonts') $Docs }

# ---- MSI ---------------------------------------------------------------------------------------
# The setup wizard's art, drawn here from the app icon so the MSI shows VectorCraft rather than
# WiX's stock bitmaps: a 493x58 banner across the top of the inner pages (the page title is drawn
# over its left side, so that stays white) and a 493x312 backdrop for the Welcome and Finish pages
# (their text sits on the right; the left 164 px are ours). Both must be 24-bit BMPs.
function New-InstallerArt([string] $IconPng, [string] $BannerOut, [string] $DialogOut) {
  Add-Type -AssemblyName System.Drawing
  $paper = [System.Drawing.ColorTranslator]::FromHtml('#efe9dc')
  $accent = [System.Drawing.ColorTranslator]::FromHtml('#e8573f')
  $icon = [System.Drawing.Image]::FromFile($IconPng)
  try {
    foreach ($spec in @(@($BannerOut, 493, 58), @($DialogOut, 493, 312))) {
      $bmp = New-Object System.Drawing.Bitmap $spec[1], $spec[2], ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
      $g = [System.Drawing.Graphics]::FromImage($bmp)
      try {
        $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::AntiAlias
        $g.Clear([System.Drawing.Color]::White)
        if ($spec[2] -eq 58) {
          $g.DrawImage($icon, 493 - 46 - 8, 6, 46, 46)
        } else {
          $panel = New-Object System.Drawing.SolidBrush $paper
          $stripe = New-Object System.Drawing.SolidBrush $accent
          $g.FillRectangle($panel, 0, 0, 164, 312)
          $g.FillRectangle($stripe, 160, 0, 4, 312)
          $g.DrawImage($icon, 18, 64, 124, 124)
          $panel.Dispose(); $stripe.Dispose()
        }
      } finally { $g.Dispose() }
      $bmp.Save($spec[0], [System.Drawing.Imaging.ImageFormat]::Bmp)
      $bmp.Dispose()
    }
  } finally { $icon.Dispose() }
}
$Banner = Join-Path $Stage 'installer-banner.bmp'
$Dialog = Join-Path $Stage 'installer-dialog.bmp'
New-InstallerArt (Join-Path $Root 'assets\app-icon\hicolor\256x256\apps\ai.storyteller.vectorcraft.png') $Banner $Dialog

$Msi = Join-Path $Dist "vectorcraft-$Version-windows-$Arch.msi"
Invoke-Native 'wix build' {
  wix build (Join-Path $PSScriptRoot 'vectorcraft.wxs') -arch $Arch `
    -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
    -culture en-US -loc (Join-Path $PSScriptRoot 'vectorcraft.en-us.wxl') `
    -d "Version=$MsiVersion" -d "DisplayVersion=$Version" -d "BinDir=$Stage" -d "IconPath=$(Join-Path $Root 'assets\app-icon\vectorcraft.ico')" `
    -d "DocsDir=$Docs" -d "FontsDir=$Fonts" -d "BannerBmp=$Banner" -d "DialogBmp=$Dialog" `
    -o $Msi
}
# Check the compiled scope, path and registration contract before signing.
& (Join-Path $PSScriptRoot 'check-install-policy.ps1') -MsiPath $Msi
# wix writes its debug symbols (.wixpdb) next to the MSI; keep them out of the release assets.
Remove-Item -Force -ErrorAction SilentlyContinue ([IO.Path]::ChangeExtension($Msi, '.wixpdb'))
Invoke-Sign $Msi

# ---- portable zip ------------------------------------------------------------------------------
$Portable = Join-Path $TargetDir "windows-package\vectorcraft-$Version-windows-$Arch-portable"
Remove-Item -Recurse -Force $Portable -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $Portable | Out-Null
Copy-Item (Join-Path $Stage '*.exe'), (Join-Path $Stage $HandlerDll) $Portable
Copy-Item -Recurse (Join-Path $Docs '*') $Portable
Copy-Item -Recurse $Fonts $Portable
# portable.txt beside vectorcraft.exe switches on portable mode: settings, libraries, recovery
# files and logs go to VectorCraftData\ next to the exe instead of %APPDATA% (#1366; see profile.rs).
Copy-Item (Join-Path $PSScriptRoot 'portable.txt') $Portable
$Zip = Join-Path $Dist "vectorcraft-$Version-windows-$Arch-portable.zip"
Remove-Item -Force $Zip -ErrorAction SilentlyContinue
Compress-Archive -Path $Portable -DestinationPath $Zip

# Smoke-test the CLI when this machine can run it. An ARM64 build made on an x64 runner can't run
# here; .github/workflows/windows-arm64.yml installs and runs it on ARM64 instead.
$HostArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($Arch -ne 'arm64' -or $HostArch -eq 'arm64') {
  Invoke-Native 'vectorcraft-cli --version' { & (Join-Path $Stage 'vectorcraft-cli.exe') --version }
  # Start the app from the folder in the portable zip, open a document and check that it keeps running.
  # Without Python, `python` is either unknown or the Microsoft Store's alias, which ends with an error.
  try {
    python --version *> $null
    $HasPython = $LASTEXITCODE -eq 0
  } catch {
    $HasPython = $false
  }
  if ($HasPython) {
    Invoke-Native 'start check' { python (Join-Path $Root 'packaging\start-check.py') (Join-Path $Portable 'vectorcraft.exe') }
  } elseif ($env:GITHUB_ACTIONS) {
    throw 'the start check needs Python'
  } else {
    Write-Output 'skipping the start check: Python is not installed'
  }
} else {
  Write-Output "skipping vectorcraft-cli --version and the start check: an $Arch build doesn't run on this $HostArch machine"
}
# Load the thumbnail handler and find its four COM exports when this process has its architecture
# (a DLL loads only into a process of the same architecture). This registers nothing.
$ProcessArch = [System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture.ToString().ToLowerInvariant()
if ($ProcessArch -eq $Arch) {
  Add-Type -Namespace CraftPackage -Name Native -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr LoadLibraryW(string path);
[DllImport("kernel32.dll", CharSet = CharSet.Ansi, SetLastError = true)] public static extern IntPtr GetProcAddress(IntPtr module, string name);
[DllImport("kernel32.dll")] public static extern bool FreeLibrary(IntPtr module);
'@
  $module = [CraftPackage.Native]::LoadLibraryW((Join-Path $Stage $HandlerDll))
  if ($module -eq [IntPtr]::Zero) { throw "$HandlerDll does not load (error $([Runtime.InteropServices.Marshal]::GetLastWin32Error()))" }
  try {
    foreach ($export in 'DllGetClassObject', 'DllCanUnloadNow', 'DllRegisterServer', 'DllUnregisterServer') {
      if ([CraftPackage.Native]::GetProcAddress($module, $export) -eq [IntPtr]::Zero) { throw "$HandlerDll does not export $export" }
    }
  } finally { [void][CraftPackage.Native]::FreeLibrary($module) }
  Write-Output "ok ${HandlerDll}: loads and exports its COM entry points"
} else {
  Write-Output "skipping the $HandlerDll load check: an $Arch DLL doesn't load into this $ProcessArch process"
}
Get-Item $Msi, $Zip | Format-Table Name, Length
