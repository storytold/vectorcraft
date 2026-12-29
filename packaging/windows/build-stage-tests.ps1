# The -BuildStage argument of the Windows packaging scripts, run with cargo on a small workspace that has
# the packages and profiles the scripts name and one library crate. The scripts are copies of this
# repository's. packaging/build-stage-tests.py does the same for the shell scripts.
param([Parameter(Mandatory=$true)][string] $FixtureRoot)
$ErrorActionPreference = 'Stop'
function Assert([bool] $Value, [string] $Message) { if (-not $Value) { throw $Message } }
function Assert-Refused([string] $Pattern, [scriptblock] $Block) {
  $message = $null
  try { & $Block | Out-Null } catch { $message = "$_" }
  Assert ($null -ne $message) "accepted: $Block"
  Assert ($message -like "*$Pattern*") "refused with another message: $message"
}

$base = Join-Path ([IO.Path]::GetFullPath($FixtureRoot)) ('build-stage-' + [Guid]::NewGuid().ToString('N'))
$repo = Join-Path $base 'repo'
$target = Join-Path $base 'target'
$suffix = if ($IsWindows) { '.exe' } else { '' }
$files = @{
  '.gitignore' = '__pycache__/'
  'Cargo.toml' = @'
[workspace]
resolver = "2"
members = ["core", "app", "cli", "handler"]

[workspace.package]
version = "1.2.3"

[profile.release]
lto = "thin"

[profile.nightly]
inherits = "release"
'@
  'core/Cargo.toml' = "[package]`nname = `"fixture-core`"`nversion = `"0.1.0`"`nedition = `"2021`"`n"
  'core/src/lib.rs' = 'pub fn word() -> &''static str { "fixture" }'
  'app/Cargo.toml' = "[package]`nname = `"vectorcraft`"`nversion = `"1.2.3`"`nedition = `"2021`"`n`n[dependencies]`nfixture-core = { path = `"../core`" }`n"
  'app/build.rs' = 'fn main() { println!("cargo:rerun-if-changed=build.rs"); }'
  'app/src/main.rs' = 'fn main() { println!("{}", fixture_core::word()); }'
  'cli/Cargo.toml' = "[package]`nname = `"vectorcraft-cli`"`nversion = `"1.2.3`"`nedition = `"2021`"`n`n[dependencies]`nfixture-core = { path = `"../core`" }`n"
  'cli/src/main.rs' = 'fn main() { println!("{}", fixture_core::word()); }'
  'handler/Cargo.toml' = "[package]`nname = `"vectorcraft-thumbnail-handler`"`nversion = `"1.2.3`"`nedition = `"2021`"`n`n[lib]`ncrate-type = [`"cdylib`"]`n`n[dependencies]`nfixture-core = { path = `"../core`" }`n"
  'handler/src/lib.rs' = '#[no_mangle] pub extern "C" fn length() -> usize { fixture_core::word().len() }'
}
$names = 'CARGO_TARGET_DIR', 'CARGO_BUILD_TARGET', 'CRAFT_FONTS_DIR', 'DIST', 'RUSTC_WRAPPER', 'VECTORCRAFT_VERSION',
  'VECTORCRAFT_BUILD_SHA', 'VECTORCRAFT_BUILD_DATE', 'VECTORCRAFT_BUILD_CHANNEL', 'VECTORCRAFT_PACKAGED',
  'VECTORCRAFT_REQUIRE_WINRES', 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS'
$saved = @{}
foreach ($name in $names) {
  $saved[$name] = [Environment]::GetEnvironmentVariable($name)
  Remove-Item "Env:$name" -ErrorAction SilentlyContinue
}
New-Item -ItemType Directory -Force -Path $repo | Out-Null
Push-Location $repo
try {
  foreach ($name in $files.Keys) {
    $path = Join-Path $repo $name
    New-Item -ItemType Directory -Force -Path (Split-Path $path) | Out-Null
    [IO.File]::WriteAllText($path, $files[$name])
  }
  Copy-Item -Recurse (Join-Path $PSScriptRoot '..') (Join-Path $repo 'packaging')
  cargo generate-lockfile --offline
  git init -q
  git add -A
  git -c user.name=fixture -c user.email=fixture@invalid -c commit.gpgsign=false commit -q -m fixture
  if ($LASTEXITCODE -ne 0) { throw 'cannot create the git fixture' }
  $env:CARGO_TARGET_DIR = $target
  $env:DIST = Join-Path $base 'dist'
  $env:VECTORCRAFT_BUILD_DATE = '2026-11-24'
  . (Join-Path $repo 'packaging/windows/build-stage.ps1')

  # The stages of one build, for this machine's own target.
  $arguments = '--release', '--locked', '-p', 'vectorcraft', '-p', 'vectorcraft-cli', '-p', 'vectorcraft-thumbnail-handler'
  $run = { param($stage, $cargo = $arguments) Invoke-StageBuild $stage 'fixture' $repo $target '1.2.3' @($app, $cli) $cargo }
  $app = Join-Path $target "release/vectorcraft$suffix"
  $cli = Join-Path $target "release/vectorcraft-cli$suffix"
  $library = Join-Path $repo 'core/src/lib.rs'
  Assert-Refused 'needs a finished -BuildStage libraries' { & $run 'link' }
  Assert-Refused 'needs a finished -BuildStage libraries' { & $run 'link-package' }
  & $run 'libraries'
  Assert (-not (Test-Path -LiteralPath $app)) 'the libraries stage built a program'
  Assert ($null -eq $env:RUSTC_WRAPPER -and $null -eq $env:VECTORCRAFT_STAGE) 'the stage left its variables set'
  Assert-Refused 'needs a finished -BuildStage link' { & $run 'package' }
  Assert-Refused 'ran for another commit' { & $run 'link' @('--release', '--locked', '-p', 'vectorcraft') }
  git -c user.name=fixture -c user.email=fixture@invalid -c commit.gpgsign=false commit -q --allow-empty -m fixture
  if ($LASTEXITCODE -ne 0) { throw 'cannot advance the git fixture' }
  Assert-Refused 'ran for another commit' { & $run 'link' }
  $fonts = Join-Path $base 'fonts'
  New-Item -ItemType Directory -Path $fonts | Out-Null
  $env:CRAFT_FONTS_DIR = $fonts
  & $run 'libraries'
  & $run 'link'
  Assert ((& $app) -ceq 'fixture') 'the link stage did not build the program'
  $env:CRAFT_FONTS_DIR = $null
  Assert-Refused 'ran for another commit' { & $run 'package' }
  $env:CRAFT_FONTS_DIR = $fonts
  & $run 'package'
  # Another build in the same target folder replaced a program.
  [IO.File]::WriteAllText($cli, 'other')
  Assert-Refused 'the programs changed after -BuildStage link' { & $run 'package' }
  $env:CRAFT_FONTS_DIR = $null
  & $run 'libraries'
  Assert-Refused 'needs a finished -BuildStage link' { & $run 'package' }
  & $run 'link-package'
  & $run 'package'
  Assert-Refused 'needs an absolute CARGO_TARGET_DIR' { Invoke-StageBuild 'libraries' 'fixture' $repo 'target' '1.2.3' @($app) $arguments }
  Assert-Refused 'cannot read the checked-out commit' { Invoke-StageBuild 'libraries' 'fixture' $base $target '1.2.3' @($app) $arguments }
  # The library is changed after the libraries stage.
  & $run 'libraries'
  & $run 'link'
  [IO.File]::AppendAllText($library, "`n// changed`n")
  (Get-Item -LiteralPath $library).LastWriteTimeUtc = [DateTime]::UtcNow.AddSeconds(10)
  Assert-Refused 'cargo build (stage link) failed' { & $run 'link' }
  Assert-Refused 'needs a finished -BuildStage link' { & $run 'package' }
  git checkout -q -- core
  Write-Output 'build stages, their order and the refusal of a changed library passed'

  # The arguments of the packaging scripts.
  $package = Join-Path $repo 'packaging/windows/package.ps1'
  Assert-Refused 'cannot be used together' { & $package -SkipBuild -BuildStage link }
  Assert-Refused 'BuildStage' { & $package -BuildStage compile }
  Assert-Refused 'needs a finished -BuildStage link' { & $package -BuildStage package }
  if ($IsWindows) {
    $programs = Join-Path $target 'x86_64-pc-windows-msvc'
    & $package -Arch x64 -BuildStage libraries
    Assert (-not (Test-Path -LiteralPath (Join-Path $programs 'release/vectorcraft.exe'))) 'package.ps1 built a program in the libraries stage'
    & $package -Arch x64 -BuildStage link
    foreach ($name in 'vectorcraft.exe', 'vectorcraft-cli.exe', 'vectorcraft_thumbnail_handler.dll') {
      Assert (Test-Path -LiteralPath (Join-Path $programs "release/$name")) "package.ps1 did not build $name"
    }
    $head = (git rev-parse HEAD).Trim()
    $env:VECTORCRAFT_BUILD_SHA = $head
    $env:VECTORCRAFT_VERSION = '1.2.3-nightly.20261124.17.1.g' + $head.Substring(0, 12)
    & $package -Arch x64 -Nightly -BuildOnly -BuildStage libraries
    Assert (-not (Test-Path -LiteralPath (Join-Path $programs 'nightly/vectorcraft.exe'))) 'nightly.ps1 built a program in the libraries stage'
    Assert-Refused 'needs a finished -BuildStage link' { & $package -Arch x64 -Nightly -BuildOnly -BuildStage package }
    # The fixture's program is a console program, so the check after the link refuses it.
    Assert-Refused 'nightly executable must be x86_64 Windows GUI' { & $package -Arch x64 -Nightly -BuildOnly -BuildStage link }
    Assert (Test-Path -LiteralPath (Join-Path $programs 'nightly/vectorcraft.exe')) 'nightly.ps1 did not build the program'
  }
  Assert (@(Get-ChildItem -LiteralPath $env:DIST -ErrorAction SilentlyContinue).Count -eq 0) 'a stage before packaging wrote an artifact'
  Write-Output 'the packaging scripts pass their build stage on'
} finally {
  Pop-Location
  foreach ($name in $names) {
    if ($null -eq $saved[$name]) { Remove-Item "Env:$name" -ErrorAction SilentlyContinue } else { Set-Item "Env:$name" $saved[$name] }
  }
  Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue
}
# The suite's runner reads the last exit code, which a refused build leaves set.
$global:LASTEXITCODE = 0
