<#
  Stages of the packaging scripts' cargo build on Windows; packaging/build-stage.sh does the same for
  the other systems and describes the stages. package.ps1 and nightly.ps1 dot-source this file.

  -BuildStage <name> runs a part of the build: all (the default), libraries, link, package or
  link-package. link and link-package fail when Cargo compiles a library crate again. A stage also
  fails when the stage before it has not finished in this target folder for the same commit, version,
  date, channel, fonts folder (CRAFT_FONTS_DIR) and cargo arguments. package also fails when a
  program changed after the link stage.
#>

# Whether the stage ends before packaging.
function Test-StageEndsBeforePackaging([string] $BuildStage) { return $BuildStage -in 'libraries', 'link' }

# Run a program and fail on its exit code.
function Invoke-StageCommand([string] $What, [scriptblock] $Block) {
  & $Block
  if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

# cargo build through the rustc wrapper, which compiles the crates of one stage (libraries or link).
function Invoke-StageCargo([string] $Root, [string] $Folder, [string] $CargoStage, [string[]] $CargoArguments) {
  $wrapper = Join-Path $Folder 'stage-rustc.exe'
  $previousWrapper = $env:RUSTC_WRAPPER
  Push-Location $Root
  try {
    Invoke-StageCommand 'compiling the rustc wrapper' { rustc --edition 2024 -o $wrapper (Join-Path $Root 'packaging/stage-rustc.rs') }
    $env:VECTORCRAFT_STAGE = $CargoStage
    $env:VECTORCRAFT_STAGE_INNER_WRAPPER = if ($null -ne $previousWrapper) { $previousWrapper } else { $env:CARGO_BUILD_RUSTC_WRAPPER }
    $env:RUSTC_WRAPPER = $wrapper
    Invoke-StageCommand "cargo build (stage $CargoStage)" { cargo build @CargoArguments }
  } finally {
    Pop-Location
    $env:RUSTC_WRAPPER = $previousWrapper
    $env:VECTORCRAFT_STAGE = $null
    $env:VECTORCRAFT_STAGE_INNER_WRAPPER = $null
  }
}

# Fail unless the stage $Needed finished for this identity.
function Assert-StageFinished([string] $Record, [string] $Needed, [string] $BuildStage, [string] $Identity) {
  $path = "$Record.$Needed"
  if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "-BuildStage $BuildStage needs a finished -BuildStage $Needed ($path is missing)" }
  if ([IO.File]::ReadAllText($path) -cne $Identity) {
    throw "-BuildStage $Needed ran for another commit, version, date, channel, fonts folder or cargo arguments than this -BuildStage $BuildStage"
  }
}

# Delete a stage's record if there is one; a record that cannot be deleted ends the build.
function Remove-StageRecord([string] $Path) {
  if (Test-Path -LiteralPath $Path) { Remove-Item -LiteralPath $Path -Force -ErrorAction Stop }
}

# The SHA-256 of every program, one per line.
function Get-StageProgramHashes([string[]] $Programs) {
  $hashes = foreach ($program in $Programs) { (Get-FileHash -LiteralPath $program -Algorithm SHA256).Hash }
  return $hashes -join "`n"
}

# Run the part of `cargo build` that belongs to a stage other than all. $Name tells apart the builds
# that share a target folder. $Programs are the files the link stage builds.
function Invoke-StageBuild([string] $BuildStage, [string] $Name, [string] $Root, [string] $TargetDir, [string] $Version, [string[]] $Programs, [string[]] $CargoArguments) {
  if (-not [IO.Path]::IsPathFullyQualified($TargetDir)) { throw "-BuildStage $BuildStage needs an absolute CARGO_TARGET_DIR, not '$TargetDir'" }
  $folder = Join-Path $TargetDir 'packaging-stages'
  New-Item -ItemType Directory -Force -Path $folder | Out-Null
  $record = Join-Path $folder $Name
  $head = git -C $Root rev-parse HEAD
  if ($LASTEXITCODE -ne 0) { throw 'cannot read the checked-out commit' }
  $identity = @($head, $Version, $env:VECTORCRAFT_BUILD_SHA, $env:VECTORCRAFT_BUILD_DATE,
    $env:VECTORCRAFT_BUILD_CHANNEL, $env:CRAFT_FONTS_DIR, ($CargoArguments -join ' ')) -join "`n"
  switch ($BuildStage) {
    'libraries' {
      Remove-StageRecord "$record.libraries"
      Remove-StageRecord "$record.link"
      Invoke-StageCargo $Root $folder 'libraries' $CargoArguments
      [IO.File]::WriteAllText("$record.libraries", $identity)
      Write-Output '==> compiled the library crates (-BuildStage libraries)'
    }
    { $_ -in 'link', 'link-package' } {
      Assert-StageFinished $record 'libraries' $BuildStage $identity
      Remove-StageRecord "$record.link"
      Invoke-StageCargo $Root $folder 'link' $CargoArguments
      [IO.File]::WriteAllText("$record.programs", (Get-StageProgramHashes $Programs))
      [IO.File]::WriteAllText("$record.link", $identity)
      Write-Output "==> built the programs (-BuildStage $BuildStage)"
    }
    'package' {
      Assert-StageFinished $record 'link' $BuildStage $identity
      if ([IO.File]::ReadAllText("$record.programs") -cne (Get-StageProgramHashes $Programs)) { throw 'the programs changed after -BuildStage link built them' }
    }
    default { throw "unknown build stage '$BuildStage'" }
  }
}
